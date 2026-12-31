import { useRef, useState } from "react";
import type { SshHost, SshPreflight } from "@/api/api.gen";
import { useSshConnectAttempt } from "@/hooks/useSshConnectAttempt";
import { useSshMasterStatuses } from "@/hooks/useSshMasterStatuses";
import { useWorkspace } from "@/hooks/useWorkspace";
import { mutRetryEngineHost } from "@/mutations/settings";
import { errorText } from "@/utils/errorText";

export function useSshHostConnections(hosts: SshHost[] | null) {
  const workspace = useWorkspace();
  const { call } = workspace;
  const [tests, setTests] = useState<Partial<Record<string, SshPreflight>>>({});
  const activeAttempt = useRef(0);
  const [probing, setProbing] = useState(false);
  const connection = useSshConnectAttempt();
  const checkedHosts = hosts
    ?.filter((host) => {
      const test = tests[host.host] ?? host.lastTest;
      return test?.reachable && test.toolsFound;
    })
    .map((host) => host.host) ?? [];
  const [masterRunning, markMasterRunning] = useSshMasterStatuses(checkedHosts);
  const [busyHost, setBusyHost] = useState<string | null>(null);
  const [hostError, setHostError] = useState<{ host: string; message: string } | null>(null);
  const showTest = (host: string, test: SshPreflight) => setTests((tests) => ({ ...tests, [host]: test }));

  function connect(host: string) {
    activeAttempt.current += 1;
    setProbing(false);
    connection.connect(host);
  }

  function cancelConnect() {
    activeAttempt.current += 1;
    setProbing(false);
    connection.stop();
  }

  async function hostAction(host: string, action: () => Promise<void>) {
    setBusyHost(host);
    setHostError(null);
    try {
      await action();
    } catch (error) {
      setHostError({ host, message: errorText(error) });
    } finally {
      setBusyHost(null);
    }
  }

  const retry = (host: string) => hostAction(host, async () => { await mutRetryEngineHost.runAsHeadlessPromise(workspace, host, {}); });

  const test = (host: string, reference: string | null) => hostAction(host, async () => showTest(host, await call("settings.sshPreflight", null, { host, container: reference?.trim() || null })));

  function forgetTest(host: string) {
    if (connection.host === host) cancelConnect();
    setTests(({ [host]: _, ...rest }) => rest);
  }

  async function completeConnect(host: string, reference: string | null, connected: Omit<SshPreflight, "container">) {
    markMasterRunning(host);
    if (reference === null) {
      showTest(host, { ...connected, container: null });
      connection.stop();
      return;
    }
    const attempt = activeAttempt.current;
    const container = { reference: reference.trim(), ready: false };
    setProbing(true);
    const result = await call("settings.sshPreflight", null, { host, container: container.reference }).then(
      (result) => ({ ...result, container: result.container ?? { ...container, error: result.error ?? null } }),
      (error: unknown) => ({ ...connected, container: { ...container, error: errorText(error) } }),
    );
    if (activeAttempt.current !== attempt) return;
    showTest(host, result);
    setProbing(false);
    connection.stop();
  }

  function failConnect(host: string, reference: string | null, error: string) {
    connection.fail();
    showTest(host, {
      container: reference === null ? null : { reference: reference.trim(), ready: false, error },
      reachable: false,
      toolsFound: false,
      missingTools: [],
      error,
      testedAt: Date.now(),
    });
  }

  return { tests, masterRunning, connection, probing, busyHost, hostError, connect, cancelConnect, completeConnect, failConnect, test, retry, forgetTest };
}
