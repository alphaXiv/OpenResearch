import { useEffect, useRef, useState } from "react";
import type { Run } from "@/api/api";
import { createLogFollower, INITIAL_LOG_VIEW, shouldRecover, type LogSeek } from "@/api/logWindow";
import { m } from "@/paraglide/messages.js";
import { hostForRun } from "@/queries/engineHosts";
import { mountTerminal } from "@/utils/terminal";
import { useWorkspace } from "./useWorkspace";

export function useRunLog(run: Pick<Run, "id" | "host" | "backend">, seek: LogSeek | null, onSeekTaken?: (seek: LogSeek) => void) {
  const { fetchLogPage } = useWorkspace().api;
  const { listen } = useWorkspace().events;
  const { useEngineHosts } = useWorkspace().queries;

  const terminalRef = useRef<HTMLDivElement>(null);
  const follower = useRef<ReturnType<typeof createLogFollower> | null>(null);
  const [view, setView] = useState(INITIAL_LOG_VIEW);
  const runId = run.id;

  const pageHost = hostForRun(useEngineHosts(), { host: view.unavailable?.host ?? run.host, backend: run.backend });
  const hostLive = pageHost?.status === "live";
  const hostEpoch = useRef(0);
  useEffect(() => {
    if (hostLive) hostEpoch.current += 1;
  }, [hostLive]);

  const seekRef = useRef(seek);
  seekRef.current = seek;
  useEffect(() => {
    const wrap = terminalRef.current;
    if (!wrap) return undefined;
    const mounted = mountTerminal(wrap, true);
    const term = mounted.terminal;
    const log = createLogFollower({
      unstableMessage: m.log_generation_unstable(),
      fetchPage: (span, ident) => fetchLogPage(runId, span.start, span.end, ident),
      sink: {
        reset: () => term.reset(),
        write: (text) => term.write(text),
        // xterm snaps back to the bottom unless its viewport has synced to the new rows, which takes a frame.
        scrollToTop: () => term.write("", () => requestAnimationFrame(() => term.scrollToTop())),
      },
      publish: setView,
      epoch: () => hostEpoch.current,
    });
    follower.current = log;
    const unsubscribe = listen({
      "run.log"(event) {
        if (event.runId === runId) log.onLog(event);
      },
      resync: () => log.onReconnect(),
    });
    if (!seekRef.current) log.follow();

    return () => {
      log.dispose();
      follower.current = null;
      unsubscribe();
      mounted.dispose();
    };
  }, [runId, fetchLogPage, listen]);

  const onSeekTakenRef = useRef(onSeekTaken);
  onSeekTakenRef.current = onSeekTaken;
  useEffect(() => {
    if (!seek) return;
    follower.current?.seek(seek);
    onSeekTakenRef.current?.(seek);
  }, [seek]);

  useEffect(() => {
    if (shouldRecover(view.unavailable, hostLive, hostEpoch.current)) follower.current?.reload();
  }, [hostLive, view.unavailable]);

  return { terminalRef, follower, view };
}
