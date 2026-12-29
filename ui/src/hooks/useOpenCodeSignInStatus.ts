import { useEffect, useRef, useState } from "react";
import type { OpenCodeSignIn } from "@/api/api";
import { useWorkspace } from "@/hooks/useWorkspace";

export function useOpenCodeSignInStatus(signIn: OpenCodeSignIn, onComplete: () => void) {
  const { getOpenCodeSignIn, sendOpenCodeSignInCode } = useWorkspace().api;
  const [status, setStatus] = useState<{ status: "pending" | "complete" | "failed" | "expired"; message?: string }>({ status: "pending" });
  const [code, setCode] = useState("");
  const [sending, setSending] = useState(false);
  const [sent, setSent] = useState(false);
  const [misses, setMisses] = useState(0);
  const completeRef = useRef(onComplete);
  completeRef.current = onComplete;

  useEffect(() => {
    if (status.status !== "pending") return undefined;
    const controller = new AbortController();
    const timer = setTimeout(() => {
      void getOpenCodeSignIn(signIn.attempt, controller.signal).then((next) => {
        setMisses(0);
        setStatus(next);
        if (next.status === "complete") completeRef.current();
      }, (cause: unknown) => {
        if (controller.signal.aborted) return;
        if (misses < 4) setMisses(misses + 1);
        else setStatus({ status: "failed", message: cause instanceof Error ? cause.message : String(cause) });
      });
    }, 1500 * 2 ** misses);
    return () => { clearTimeout(timer); controller.abort(); };
  }, [signIn.attempt, status, misses, getOpenCodeSignIn]);

  const send = async () => {
    if (!code.trim() || sending) return;
    setSending(true);
    try {
      await sendOpenCodeSignInCode(signIn.attempt, code.trim());
      setSent(true);
    } catch (cause) {
      setStatus({ status: "failed", message: cause instanceof Error ? cause.message : String(cause) });
    } finally { setSending(false); }
  };

  const changeCode = (value: string) => {
    setCode(value);
    setSent(false);
  };

  return { status, code, changeCode, sending, sent, send };
}
