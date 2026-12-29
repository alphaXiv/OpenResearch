import { useCallback, useEffect, useEffectEvent, useRef, useState, type RefObject } from "react";
import { errorText } from "@/utils/errorText";
import type { MountedTerminal } from "@/utils/terminal";

export function useTerminalSession(
  element: RefObject<HTMLDivElement | null>,
  identity: string,
  open: (element: HTMLDivElement) => Promise<MountedTerminal>,
) {
  const session = useRef<{
    identity: string;
    mounted: MountedTerminal | null;
    disposed: boolean;
  } | null>(null);
  const [ready, setReady] = useState(0);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  const create = useEffectEvent(open);

  const retry = useCallback(() => {
    setLoadError(null);
    setAttempt((value) => value + 1);
  }, []);

  useEffect(() => {
    const wrap = element.current;
    if (!wrap) return undefined;
    if (session.current?.identity !== identity) {
      if (session.current) {
        session.current.disposed = true;
        session.current.mounted?.dispose();
      }
      setLoadError(null);
      const entry: { identity: string; mounted: MountedTerminal | null; disposed: boolean } = {
        identity,
        mounted: null,
        disposed: false,
      };
      session.current = entry;
      void create(wrap)
        .then((mounted) => {
          if (entry.disposed || session.current !== entry || !wrap.isConnected) {
            mounted.dispose();
            return;
          }
          entry.mounted = mounted;
          setReady((value) => value + 1);
        })
        .catch((error: unknown) => {
          if (entry.disposed || session.current !== entry) return;
          session.current = null;
          setLoadError(errorText(error));
        });
    }
    const { current } = session;
    return () =>
      queueMicrotask(() => {
        if (!wrap.isConnected && session.current === current) {
          current.disposed = true;
          current.mounted?.dispose();
          session.current = null;
        }
      });
  }, [identity, element, attempt]);

  return { session, ready, loadError, retry };
}
