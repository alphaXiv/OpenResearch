import { useState } from "react";
import type { SlurmPreflight } from "@/api/api.gen";
import { useSshMasterStatuses } from "@/hooks/useSshMasterStatuses";

export function useSlurmConnection(host: string) {
  const [test, setTest] = useState<SlurmPreflight | null>(null);
  const [connecting, setConnecting] = useState(false);
  const [failed, setFailed] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const readyHost = host && test?.reachable && test.slurmFound && test.toolsFound ? [host] : [];
  const [masterRunning, markMasterRunning] = useSshMasterStatuses(readyHost);

  function connect() {
    setFailed(false);
    setAttempt((current) => current + 1);
    setConnecting(true);
  }

  function cancel() {
    setFailed(false);
    setConnecting(false);
  }

  function reset() {
    setTest(null); // a badge earned by cluster A must not vouch for cluster B
    cancel();
  }

  function complete(result: SlurmPreflight) {
    setTest(result);
    markMasterRunning(host);
    cancel();
  }

  function fail(error: string) {
    setFailed(true);
    setTest({
      reachable: false,
      slurmFound: false,
      toolsFound: false,
      partitions: [],
      error,
    });
  }

  return { test, connecting, failed, attempt, masterRunning: masterRunning[host], connect, cancel, reset, complete, fail };
}
