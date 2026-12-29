import { useRef, useState } from "react";
import type { SshHost, SshPreflight } from "@/api/api.gen";
import { useSshMasterStatuses } from "@/hooks/useSshMasterStatuses";
import { useWorkspace } from "@/hooks/useWorkspace";
import { mutRetryEngineHost } from "@/mutations/settings";

export function useSshHostConnections(hosts: SshHost[] | null) {
  const workspace = useWorkspace();
  const { testSshExecution } = workspace.api;
  const [tests, setTests] = useState<Partial<Record<string, SshPreflight>>>({});
  const activeAttempt = useRef(0);
  const [probing, setProbing] = useState(false);
  const [connectingHost, setConnectingHost] = useState<string | null>(null);
  const [connectionFailed, setConnectionFailed] = useState(false);
  const [connectionAttempt, setConnectionAttempt] = useState(0);
  const checkedHosts = hosts
    ?.filter((host) => {
      const test = tests[host.host] ?? host.lastTest;
      return test?.reachable && test.toolsFound;
    })
    .map((host) => host.host) ?? [];
  const [masterRunning, markMasterRunning] = useSshMasterStatuses(checkedHosts);
  const [busyHost, setBusyHost] = useState<string | null>(null);
  const [hostError, setHostError] = useState<{ host: string; message: string } | null>(null);

  function connect(host: string) {
    activeAttempt.current += 1;
    setProbing(false);
    setConnectionFailed(false);
    setConnectionAttempt((attempt) => attempt + 1);
    setConnectingHost(host);
  }

  async function hostAction(host: string, action: () => Promise<void>) {
    setBusyHost(host);
    setHostError(null);
    try {
      await action();
    } catch (error) {
      setHostError({ host, message: error instanceof Error ? error.message : String(error) });
    } finally {
      setBusyHost(null);
    }
  }

  const retry = (host: string) => hostAction(host, async () => { await mutRetryEngineHost.runAsHeadlessPromise(workspace, host, {}); });

  const test = (host: string, reference: string | null) => hostAction(host, async () => {
    const result = await testSshExecution(host, reference?.trim() || null);
    setTests((tests) => ({ ...tests, [host]: result }));
  });

  function cancelConnect() {
    activeAttempt.current += 1;
    setProbing(false);
    setConnectionFailed(false);
    setConnectingHost(null);
  }

  function forgetTest(host: string) {
    if (connectingHost === host) cancelConnect();
    setTests((tests) => {
      const next = { ...tests };
      delete next[host];
      return next;
    });
  }

  function completeConnect(host: string, reference: string | null, connected: Omit<SshPreflight, "container">) {
    markMasterRunning(host);
    const attempt = activeAttempt.current;
    if (reference === null) {
      setTests((tests) => ({ ...tests, [host]: { ...connected, container: null } }));
      setConnectionFailed(false);
      setConnectingHost(null);
      return;
    }
    setProbing(true);
    void testSshExecution(host, reference.trim()).then((result) => {
      if (activeAttempt.current !== attempt) return;
      setTests((tests) => ({ ...tests, [host]: {
        ...result,
        container: result.container ?? { reference: reference.trim(), ready: false, error: result.error ?? null },
      } }));
    }).catch((error: unknown) => {
      if (activeAttempt.current !== attempt) return;
      setTests((tests) => ({ ...tests, [host]: {
        ...connected,
        container: { reference: reference.trim(), ready: false, error: error instanceof Error ? error.message : String(error) },
      } }));
    }).finally(() => {
      if (activeAttempt.current !== attempt) return;
      setProbing(false);
      setConnectionFailed(false);
      setConnectingHost(null);
    });
  }

  function failConnect(host: string, reference: string | null, error: string) {
    setConnectionFailed(true);
    setTests((tests) => ({
      ...tests,
      [host]: {
        container: reference === null ? null : { reference: reference.trim(), ready: false, error },
        reachable: false,
        toolsFound: false,
        missingTools: [],
        error,
        testedAt: Date.now(),
      },
    }));
  }

  return {
    tests,
    masterRunning,
    connectingHost,
    connectionFailed,
    connectionAttempt,
    probing,
    busyHost,
    hostError,
    connect,
    cancelConnect,
    completeConnect,
    failConnect,
    test,
    retry,
    forgetTest,
  };
}
