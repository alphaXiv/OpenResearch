import { routePath } from "@/api/apiPath";
import { useTerminalSession } from "@/hooks/useTerminalSession";
import { useWorkspace } from "@/hooks/useWorkspace";
import { useEffect, useRef, useState, type RefObject } from "react";
import { Check, X } from "lucide-react";
import type { SlurmPreflight, SshPreflight } from "@/api/api.gen";
import { ltr } from "@/utils/i18n";
import { m } from "@/paraglide/messages.js";
import { isRecord } from "@/utils/workspaceState";
import { errorText } from "@/utils/errorText";
import { Button, Spinner } from "@/components/ui";
import { mountTerminal, type TerminalPalette } from "@/utils/terminal";

export type SshConnectResult =
  | { backend: "ssh"; result: SshPreflight }
  | { backend: "slurm"; result: SlurmPreflight };

const TERMINAL_CLASS_NAME = "overflow-hidden rounded-md bg-terminal p-2";

function isStringArray(value: unknown): value is string[] {
  return Array.isArray(value) && value.every((item: unknown) => typeof item === "string");
}

function isSshPreflight(value: unknown): value is SshPreflight {
  return (
    isRecord(value) &&
    typeof value.reachable === "boolean" &&
    typeof value.toolsFound === "boolean" &&
    (value.missingTools === undefined || isStringArray(value.missingTools)) &&
    (value.error === null || typeof value.error === "string") &&
    typeof value.testedAt === "number"
  );
}

function isSlurmPreflight(value: unknown): value is SlurmPreflight {
  return (
    isRecord(value) &&
    typeof value.reachable === "boolean" &&
    typeof value.slurmFound === "boolean" &&
    typeof value.toolsFound === "boolean" &&
    isStringArray(value.partitions) &&
    (value.error === null || typeof value.error === "string")
  );
}

function connectionResult(value: unknown): SshConnectResult | null {
  if (!isRecord(value) || value.type !== "complete") return null;
  if (value.backend === "ssh" && isSshPreflight(value.result)) {
    return { backend: "ssh", result: value.result };
  }
  if (value.backend === "slurm" && isSlurmPreflight(value.result)) {
    return { backend: "slurm", result: value.result };
  }
  return null;
}

export function isComplete(value: unknown) {
  return isRecord(value) && value.type === "complete";
}

function serverError(value: unknown): string | null {
  return isRecord(value) && value.type === "error" && typeof value.error === "string"
    ? value.error
    : null;
}

export function SshConnectTerminal({
  host,
  backend,
  active = true,
  onComplete,
  onError,
}: {
  host: string;
  backend: "ssh" | "slurm";
  active?: boolean;
  onComplete: (result: SshConnectResult) => void;
  onError?: (error: string) => void;
}) {
  const query = new URLSearchParams({ host, backend });
  return <CommandTerminal
    path={`${routePath("settings.ssh.connect", null)}?${query}`}
    label={m.settings_ssh_connection_terminal({ host: ltr(host) })}
    promptOnly
    active={active}
    onError={onError}
    onComplete={(value) => {
      const result = connectionResult(value);
      if (!result) return false;
      onComplete(result);
      return true;
    }}
  />;
}

type CommandStatus = "running" | "done" | "failed" | "closed";

export function SettingsCommandTerminal({ path, label, className = "mt-4 overflow-hidden rounded-lg border border-border", heightClass = "h-80", onComplete, onError, onClose }: {
  path: string;
  label: string;
  className?: string;
  heightClass?: string;
  onComplete: () => void;
  onError: (error: string) => void;
  onClose: () => void;
}) {
  const [status, setStatus] = useState<CommandStatus>("running");
  return (
    <div className={className}>
      <div className="flex h-9 items-center gap-3 border-b border-b-border-variant bg-surface ps-3 pe-1.5">
        <code dir="ltr" className="min-w-0 flex-1 truncate font-mono text-xs text-subtext">
          {label}
        </code>
        <span role="status" className="flex shrink-0 items-center gap-1.5 text-xs text-subtext">
          {status === "running" ? (
            <><Spinner className="border-t-accent-amber" /> {m.settings_command_terminal_running()}</>
          ) : status === "done" ? (
            <><Check size={14} strokeWidth={2.5} className="text-accent-green" /> {m.settings_command_terminal_done()}</>
          ) : status === "failed" ? (
            <><X size={14} strokeWidth={2.5} className="text-accent-red" /> {m.settings_command_terminal_failed()}</>
          ) : (
            m.settings_command_terminal_closed()
          )}
        </span>
        <button
          type="button"
          onClick={onClose}
          aria-label={m.settings_command_terminal_close()}
          title={m.settings_command_terminal_close()}
          className="ms-1 inline-flex h-6 w-6 shrink-0 cursor-pointer items-center justify-center rounded-md border-0 bg-transparent text-muted [&:hover]:bg-highlight [&:hover]:text-text"
        >
          <X size={14} />
        </button>
      </div>
      <CommandTerminal
        path={path}
        label={label}
        heightClass={heightClass}
        frame="bare"
        palette="app"
        shellAfter
        onError={(error, sessionEnded) => {
          setStatus("failed");
          if (sessionEnded) onError(error);
        }}
        onComplete={(value) => {
          if (!isComplete(value)) return false;
          setStatus("done");
          onComplete();
          return true;
        }}
        onClosed={() => setStatus((current) => (current === "running" ? "closed" : current))}
      />
    </div>
  );
}

export function CommandTerminal({ path, label, command, heightClass = "h-40", frame = "card", palette = "dark", promptOnly = false, shellAfter = false, active = true, awaitingApproval = false, sendRef, onComplete, onError, onClosed }: {
  path: string;
  label: string;
  command?: string;
  heightClass?: string;
  frame?: "card" | "bare";
  palette?: TerminalPalette;
  promptOnly?: boolean;
  shellAfter?: boolean;
  active?: boolean;
  awaitingApproval?: boolean;
  sendRef?: RefObject<((message: object) => void) | null>;
  onComplete: (value: unknown) => boolean;
  onError?: (error: string, sessionEnded: boolean) => void;
  onClosed?: () => void;
}) {
  const { socketUrl } = useWorkspace();
  const wrapRef = useRef<HTMLDivElement>(null);
  const completeRef = useRef(onComplete);
  const errorRef = useRef(onError);
  const closedRef = useRef(onClosed);
  const [error, setError] = useState<string | null>(null);
  completeRef.current = onComplete;
  errorRef.current = onError;
  closedRef.current = onClosed;

  const { session, ready, loadError, retry } = useTerminalSession(wrapRef, JSON.stringify([path, command, awaitingApproval, palette, shellAfter]), async (wrap) => {
    const mounted = await mountTerminal(wrap, awaitingApproval, true, palette);
    const { terminal } = mounted;
    if (awaitingApproval) {
      if (command) terminal.writeln(`$ ${command}`);
      return mounted;
    }
    if (promptOnly) terminal.attachCustomKeyEventHandler(({ key }) => key !== "Tab" && key !== "Escape");
    if (active) terminal.focus();
    const url = socketUrl(path);
    const socket = new WebSocket(url);
    socket.binaryType = "arraybuffer";
    let completed = false;
    let failed = false;
    const fail = (message: string, sessionEnded: boolean) => {
      if (failed) {
        if (!sessionEnded) terminal.writeln(message);
        return;
      }
      failed = true;
      terminal.writeln(`\r\n${message}`);
      errorRef.current?.(message, sessionEnded);
      if (shellAfter && !sessionEnded) return;
      terminal.options.disableStdin = true;
      terminal.blur();
      setError(message);
    };

    const input = terminal.onData((data) => {
      if (socket.readyState === WebSocket.OPEN) socket.send(new TextEncoder().encode(data));
    });
    const resize = terminal.onResize(({ cols, rows }) => {
      if (socket.readyState === WebSocket.OPEN) {
        socket.send(JSON.stringify({ type: "resize", cols, rows }));
      }
    });
    socket.onopen = () => {
      if (command) terminal.writeln(`$ ${command}`);
      socket.send(JSON.stringify({ type: "resize", cols: terminal.cols, rows: terminal.rows }));
      if (sendRef) sendRef.current = (message) => socket.send(JSON.stringify(message));
    };
    socket.onmessage = (event) => {
      if (event.data instanceof ArrayBuffer) {
        terminal.write(new Uint8Array(event.data));
        return;
      }
      if (typeof event.data !== "string") return;
      let value: unknown;
      try {
        value = JSON.parse(event.data);
      } catch {
        return;
      }
      if (completeRef.current(value)) {
        completed = true;
        if (!shellAfter) socket.close();
        return;
      }
      const message = serverError(value);
      if (!message) return;
      if (completed) terminal.writeln(message);
      else fail(message, !shellAfter);
    };
    socket.onerror = () => fail(m.settings_terminal_closed(), true);
    socket.onclose = () => {
      if (!completed && !failed) {
        fail(m.settings_terminal_closed(), true);
        return;
      }
      if (shellAfter) {
        terminal.options.disableStdin = true;
        terminal.blur();
        closedRef.current?.();
      }
    };

    return { ...mounted, dispose: () => {
      if (sendRef) sendRef.current = null;
      socket.onopen = null;
      socket.onmessage = null;
      socket.onerror = null;
      socket.onclose = null;
      input.dispose();
      resize.dispose();
      socket.close();
      mounted.dispose();
    } };
  });

  useEffect(() => {
    if (loadError) errorRef.current?.(loadError, true);
  }, [loadError]);

  useEffect(() => {
    const terminal = session.current?.mounted?.terminal;
    if (!terminal) return;
    // Stays on while inactive: disabled stdin also drops xterm's replies, and Windows'
    // ConPTY holds the command's output until its cursor query is answered.
    terminal.options.disableStdin = awaitingApproval || error !== null;
    if (!awaitingApproval && active && error === null) terminal.focus();
    else terminal.blur();
  }, [active, error, awaitingApproval, ready, session]);

  return (
    <div className={frame === "card" ? "mt-3" : "contents"}>
      <div
        className={`relative ${heightClass} ${frame === "card" ? TERMINAL_CLASS_NAME : `overflow-hidden p-3 ${palette === "app" ? "bg-terminal-app" : "bg-terminal"}`}`}
        role="group"
        aria-label={label}
      >
        <div ref={wrapRef} className="h-full overflow-hidden" />
        {loadError && (
          <div role="alert" className={`absolute inset-0 flex flex-col items-center justify-center gap-3 p-4 text-center text-sm ${palette === "app" ? "bg-terminal-app text-subtext" : "bg-terminal text-muted"}`}>
            <p className="m-0 max-w-120">{loadError}</p>
            <Button size="small" onClick={retry}>{m.app_retry()}</Button>
          </div>
        )}
      </div>
      {error ? <p role="alert" className="sr-only">{error}</p> : null}
    </div>
  );
}

export function SshTerminalTranscript({ host, transcript }: { host: string; transcript: string }) {
  const wrapRef = useRef<HTMLDivElement>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);

  useEffect(() => {
    const wrap = wrapRef.current;
    if (!wrap) return undefined;
    let disposed = false;
    let mounted: Awaited<ReturnType<typeof mountTerminal>> | null = null;
    setLoadError(null);
    void mountTerminal(wrap, true, true)
      .then((next) => {
        if (disposed) {
          next.dispose();
          return;
        }
        mounted = next;
        next.terminal.write(transcript);
      })
      .catch((error: unknown) => {
        if (!disposed) setLoadError(errorText(error));
      });
    return () => {
      disposed = true;
      mounted?.dispose();
    };
  }, [transcript, attempt]);

  return (
    <div
      className={`relative mt-3 h-40 ${TERMINAL_CLASS_NAME}`}
      role="group"
      aria-label={m.settings_ssh_connection_terminal({ host: ltr(host) })}
    >
      <div ref={wrapRef} className="h-full overflow-hidden" />
      {loadError && (
        <div role="alert" className="absolute inset-0 flex flex-col items-center justify-center gap-3 bg-terminal p-4 text-center text-sm text-muted">
          <p className="m-0 max-w-120">{loadError}</p>
          <Button size="small" onClick={() => setAttempt((value) => value + 1)}>{m.app_retry()}</Button>
        </div>
      )}
    </div>
  );
}
