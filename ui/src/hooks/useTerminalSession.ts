import { useEffect, useEffectEvent, useRef, useState, type RefObject } from "react";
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
  const create = useEffectEvent(open);

  useEffect(() => {
    const wrap = element.current;
    if (!wrap) return undefined;
    if (session.current?.identity !== identity) {
      if (session.current) {
        session.current.disposed = true;
        session.current.mounted?.dispose();
      }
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
          console.error("Terminal failed to load", error);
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
  }, [identity, element]);

  return { session, ready };
}
