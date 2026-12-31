import { useState } from "react";

export function useSshConnectAttempt() {
  const [host, setHost] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  const [attempt, setAttempt] = useState(0);

  function connect(next: string) {
    setFailed(false);
    setAttempt((current) => current + 1);
    setHost(next);
  }

  function stop() {
    setFailed(false);
    setHost(null);
  }

  return { host, failed, attempt, connect, stop, fail: () => setFailed(true) };
}
