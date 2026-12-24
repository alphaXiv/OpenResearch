import { useWorkspace } from "../workspace";
import { useQuery } from "@tanstack/react-query";
import { askBeforeRestarting, refusesRestart, type RestartStops } from "../closeDialog";
import { useMachines } from "../machineSelection";

import { m } from "../paraglide/messages.js";
import { ltr } from "../i18n";
import { RefreshCw, X } from "lucide-react";
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { createPortal } from "react-dom";
import { dashboardProtocol, type Changes, type UpdateStatus } from "../api.gen";
import type { Workspace } from "../workspace";
import { getLocale } from "../paraglide/runtime.js";
import { mutRestartApp } from "../queries/settings";

import { EscapeScope } from "./EscapeScope";
import { Button, IconButton, Spinner } from "./ui";

export interface UpdateState {
  status: UpdateStatus | null;
  error: string | null;
}

export function useUpdateStatus(enabled = true): UpdateState {
  const { getUpdateStatusQuery } = useWorkspace().queries;

  const query = useQuery({ ...getUpdateStatusQuery(), enabled });
  return {
    status: query.data ?? null,
    error: query.error?.message ?? null,
  };
}

/** How long to wait for the relaunched server before giving up on the reload. It may
 *  download and install a held-back update first, which the server bounds at 5 minutes. */
const RESTART_TIMEOUT_MS = 360_000;
const RESTART_POLL_MS = 500;

export interface RestartState {
  restarting: boolean;
  error: string | null;
  restart: () => void;
}

export function describeChanges(changes: Changes | null): string | null {
  if (!changes) return null;
  const locale = getLocale();
  const plural = new Intl.PluralRules(locale);
  const groups = [
    [changes.features, m.update_changes_features_one, m.update_changes_features_other],
    [changes.fixes, m.update_changes_fixes_one, m.update_changes_fixes_other],
    [changes.other, m.update_changes_other_one, m.update_changes_other_other],
  ] as const;
  const parts = groups.flatMap(([count, one, other]) => (count ? [(plural.select(count) === "one" ? one : other)({ count })] : []));
  return parts.length ? new Intl.ListFormat(locale).format(parts) : null;
}

export const releaseNotesUrl = (tag: string) =>
  `https://github.com/alphaXiv/OpenResearch/releases/tag/${tag.startsWith("canary-") ? "canary" : tag.split("/").map(encodeURIComponent).join("/")}`;

export function useRestartApp(status: UpdateStatus | null): RestartState {
  const workspace = useWorkspace();
  const { getUpdateStatusQuery, getPendingWorkQuery } = workspace.queries;
  const { isCurrentScope, queryClient, dialogs } = workspace;
  const machines = useMachines();

  const [restarting, setRestarting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const unmounted = useRef(false);
  useEffect(() => {
    unmounted.current = false;
    return () => {
      unmounted.current = true;
    };
  }, []);

  const previous = status?.restartRequired ? status.instance : null;
  const asking = useRef(false);
  const restart = () => {
    if (!previous || restarting || asking.current) return;
    const options = getUpdateStatusQuery();
    const retired = () => unmounted.current || !isCurrentScope(options.queryKey);
    asking.current = true;
    const pendingWork = () => queryClient.fetchQuery({ ...getPendingWorkQuery(), staleTime: 0 }).catch(() => null);
    const machine = machines.machines.find((entry) => entry.workspace === workspace)?.id ?? "local";
    const open = (href: string) => void machines.open(machine, href);
    const accepted = async () => {
      let work = await pendingWork();
      let approved: RestartStops = { agents: [], sessions: [] };
      for (;;) {
        if (retired()) return false;
        const stops = work ? await askBeforeRestarting(dialogs, work, approved, { machine: workspace, open }) : approved;
        if (!stops || retired()) return false;
        approved = stops;
        setRestarting(true);
        setError(null);
        const stop = { stopAgents: stops.agents.length > 0, stopSessions: stops.sessions.length > 0 };
        try {
          await mutRestartApp.runAsHeadlessPromise(workspace, stop, {});
          return true;
        } catch (refusal) {
          work = await pendingWork();
          if (!work || !refusesRestart(work, stop)) throw refusal;
          setRestarting(false);
        }
      }
    };
    void (async () => {
      let stopped = false;
      const onStopped = () => {
        stopped = true;
      };
      window.addEventListener("orx:server-stopped", onStopped);
      const isStopped = () => stopped;
      const done = () => stopped || retired();
      try {
        if (!await accepted() || done()) return;
        const target = status?.installedVersion;
        if (status && target) {
          window.orxUpdateOverlay?.begin({
            from: status.build,
            to: target,
            title: m.update_overlay_applying_title(),
            body: m.update_overlay_applying_body(),
          });
        }
        const deadline = Date.now() + RESTART_TIMEOUT_MS;
        while (Date.now() < deadline) {
          await new Promise((resolve) => setTimeout(resolve, RESTART_POLL_MS));
          if (done()) return;
          const next = await queryClient.fetchQuery({ ...options, staleTime: 0 }).catch(() => null);
          if (done()) return;
          if (next && next.instance !== previous) {
            window.location.reload();
            return;
          }
        }
        throw new Error(m.update_banner_restart_timed_out());
      } catch (e) {
        if (isStopped()) return;
        window.orxUpdateOverlay?.end();
        if (retired()) return;
        setError(e instanceof Error ? e.message : String(e));
        setRestarting(false);
      } finally {
        asking.current = false;
        window.removeEventListener("orx:server-stopped", onStopped);
      }
    })();
  };
  return { restarting, error, restart };
}

const versionLabel = (version: string) => ltr(/^\d/.test(version) ? `v${version}` : version);

const PROTOCOL_RELOAD = "orx:protocol-reload";

function firstReloadFor(instance: string) {
  try {
    if (sessionStorage.getItem(PROTOCOL_RELOAD) === instance) return false;
    sessionStorage.setItem(PROTOCOL_RELOAD, instance);
    return true;
  } catch (error) {
    console.error("Could not record the reload for a new protocol", error);
    return false;
  }
}

export function UpdateHandoff({ workspace }: { workspace: Workspace }) {
  const { data: status } = useQuery(workspace.queries.getUpdateStatusQuery());
  const build = useRef<string | null>(null);
  const [unchanged, setUnchanged] = useState<HTMLElement | null>(null);

  useEffect(() => {
    if (!status) return;
    if (status.dashboardProtocol !== dashboardProtocol && firstReloadFor(status.instance)) {
      window.location.reload();
      return;
    }
    if (build.current === null) {
      build.current = status.build;
      const overlay = window.orxUpdateOverlay;
      const record = overlay?.pending();
      if (!overlay || !record) return;
      if (status.build !== record.from) {
        overlay.end();
        return;
      }
      overlay.show({
        title: m.update_overlay_unchanged_title(),
        body: m.update_overlay_unchanged_body({ current: versionLabel(record.from), version: versionLabel(record.to) }),
        busy: false,
      });
      setUnchanged(overlay.actions());
    } else if (status.build !== build.current) {
      window.location.reload();
    }
  }, [status]);

  useEffect(() => {
    const stopped = () => setUnchanged(null);
    window.addEventListener("orx:server-stopped", stopped);
    return () => window.removeEventListener("orx:server-stopped", stopped);
  }, []);

  if (!unchanged) return null;
  const close = () => {
    window.orxUpdateOverlay?.end();
    setUnchanged(null);
  };
  return createPortal(
    <EscapeScope onEscape={close}>
      <Button type="button" variant="primary" autoFocus onClick={close}>{m.update_overlay_close()}</Button>
    </EscapeScope>,
    unchanged,
  );
}

const STARTING_POLL_MS = 500;

interface ServerStop {
  reason: string | null;
  log: string;
  canUpdate?: boolean;
  preferUpdate?: boolean;
}

interface StoppedState {
  log: string;
  canUpdate: boolean;
  preferUpdate: boolean;
  actions: HTMLElement;
  details: HTMLElement;
}

export function ServerStopped({ workspace }: { workspace: Workspace }) {
  const [stopped, setStopped] = useState<StoppedState | null>(null);
  const lastStop = useRef<{ log: string; canUpdate: boolean; preferUpdate: boolean } | null>(null);
  const attempt = useRef(0);

  useEffect(() => {
    const showStopped = (body: string, meta: { log: string; canUpdate: boolean; preferUpdate: boolean }) => {
      const overlay = window.orxUpdateOverlay;
      if (!overlay) return false;
      attempt.current += 1;
      overlay.show({ title: m.server_stopped_title(), body, busy: false });
      const actions = overlay.actions();
      const details = overlay.details();
      if (!actions || !details) return false;
      lastStop.current = meta;
      setStopped({ ...meta, actions, details });
      return true;
    };
    const onStopped = (event: Event) => {
      const stop = (event as CustomEvent<ServerStop | null>).detail;
      const meta = {
        log: stop?.log ?? "",
        canUpdate: Boolean(stop?.canUpdate),
        preferUpdate: Boolean(stop?.canUpdate && stop.preferUpdate),
      };
      if (showStopped(stop?.reason || m.server_stopped_body(), meta)) {
        window.ipc?.postMessage("server:asking");
      }
    };
    const onUpdateFailed = (event: Event) => {
      const { detail } = event as CustomEvent<{ error?: string } | null>;
      const meta = lastStop.current ?? { log: "", canUpdate: true, preferUpdate: false };
      showStopped(detail?.error || m.server_stopped_body(), meta);
    };
    window.addEventListener("orx:server-stopped", onStopped);
    window.addEventListener("orx:server-update-failed", onUpdateFailed);
    return () => {
      window.removeEventListener("orx:server-stopped", onStopped);
      window.removeEventListener("orx:server-update-failed", onUpdateFailed);
    };
  }, []);

  if (!stopped) return null;
  const pollUntilReady = (current: number) => {
    void (async () => {
      const options = { ...workspace.queries.getUpdateStatusQuery(), staleTime: 0, retry: false };
      while (attempt.current === current) {
        await new Promise((resolve) => setTimeout(resolve, STARTING_POLL_MS));
        if (attempt.current !== current) return;
        if (await workspace.queryClient.fetchQuery(options).catch(() => null)) {
          window.location.reload();
          return;
        }
      }
    })();
  };
  const restart = () => {
    const current = ++attempt.current;
    setStopped(null);
    window.orxUpdateOverlay?.show({ title: m.server_starting_title(), body: m.server_starting_body(), busy: true });
    window.ipc?.postMessage("server:start");
    pollUntilReady(current);
  };
  const update = () => {
    const current = ++attempt.current;
    setStopped(null);
    window.orxUpdateOverlay?.show({ title: m.update_overlay_applying_title(), body: m.server_updating_body(), busy: true });
    if (typeof window.__orxRequestServerUpdate === "function") {
      window.__orxRequestServerUpdate();
    } else {
      window.ipc?.postMessage("server:update");
    }
    pollUntilReady(current);
  };
  const updateButton = stopped.canUpdate ? (
    <Button type="button" variant={stopped.preferUpdate ? "primary" : "default"} autoFocus={stopped.preferUpdate} onClick={update}>
      {m.server_stopped_update()}
    </Button>
  ) : null;
  const restartButton = (
    <Button type="button" variant={stopped.preferUpdate ? "default" : "primary"} autoFocus={!stopped.preferUpdate} onClick={restart}>
      {m.server_stopped_restart()}
    </Button>
  );
  return (
    <>
      {stopped.log && createPortal(
        <details
          className="min-w-0 text-sm text-text"
          onToggle={(event) => {
            const log = event.currentTarget.querySelector("pre");
            if (log) log.scrollTop = log.scrollHeight;
          }}
        >
          <summary className="cursor-pointer">{m.server_stopped_details()}</summary>
          <pre tabIndex={0} dir="ltr" className="mt-2 mb-0 max-h-48 overflow-auto whitespace-pre-wrap wrap-anywhere rounded-md bg-surface px-2 py-1.5 font-mono text-xs text-subtext outline-none focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus">{stopped.log}</pre>
        </details>,
        stopped.details,
      )}
      {createPortal(
        <EscapeScope onEscape={() => {}}>
          <Button type="button" onClick={() => window.ipc?.postMessage("app:quit")}>{m.server_stopped_quit()}</Button>
          {stopped.preferUpdate ? (
            <>
              {restartButton}
              {updateButton}
            </>
          ) : (
            <>
              {updateButton}
              {restartButton}
            </>
          )}
        </EscapeScope>,
        stopped.actions,
      )}
    </>
  );
}

let bannerHeld = false;
const bannerHeldListeners = new Set<() => void>();

export function holdUpdateBanner(held: boolean) {
  bannerHeld = held;
  bannerHeldListeners.forEach((listener) => listener());
}

export function UpdateBanner({ status, hasSidebar = false }: { status: UpdateStatus | null; hasSidebar?: boolean }) {
  const [dismissed, setDismissed] = useState<string | null>(null);
  const [shown, setShown] = useState<string | null>(null);
  const held = useSyncExternalStore(
    (listener) => {
      bannerHeldListeners.add(listener);
      return () => bannerHeldListeners.delete(listener);
    },
    () => bannerHeld,
  );

  // `installedVersion`, not `latest`: a release can land between the install and
  // the restart, and the banner must name what is actually on disk.
  const version = status?.restartRequired ? status.installedVersion ?? null : null;
  const { restarting, error, restart } = useRestartApp(status);
  const onScreen = shown !== null && dismissed !== shown;
  if (version !== shown && (!version || !held || onScreen)) setShown(version);
  if (!version || shown !== version || dismissed === version) return null;

  const canary = status?.installedTag?.startsWith("canary-");
  const changes = describeChanges(status?.changes ?? null);
  const label = versionLabel(version);

  return (
    <div
      className={`update-banner titlebar-banner flex items-center gap-2 shrink-0 min-h-11 py-1.5 px-3.5 ${hasSidebar ? "mac-titlebar:ps-titlebar-sidebar-controls" : "mac-titlebar:ps-titlebar-controls"} mac-titlebar:min-h-titlebar mac-titlebar:pt-px mac-titlebar:pb-0 win-titlebar:pe-win-controls text-sm text-text bg-accent-blue-subtle border-b border-b-accent-blue-border`}
      role="status"
    >
      <RefreshCw size={14} className={`shrink-0 text-accent-blue-strong${restarting ? " animate-spin" : ""}`} />
      <span className="min-w-0 truncate" title={error ? m.update_banner_restart_failed({ error }) : undefined}>
        {error
          ? m.update_banner_restart_failed({ error })
          : canary
          ? changes ? m.update_banner_canary_changes({ changes }) : m.update_banner_canary_ready()
          : changes ? m.update_banner_changes({ version: label, changes }) : m.update_banner_complete({ version: label })}
      </span>
      <div className="ms-auto flex shrink-0 items-center gap-2">
        {status?.installedTag && (
          <a href={releaseNotesUrl(status.installedTag)} target="_blank" rel="noreferrer" className="text-sm text-subtext underline">
            {m.settings_release_notes()}
          </a>
        )}
        {status?.canRestart && (
          <Button type="button" size="small" disabled={restarting} onClick={restart}>
            {restarting ? m.update_banner_restarting() : m.update_banner_restart()}
          </Button>
        )}
        <IconButton
          type="button"
          size="small"
          aria-label={m.update_banner_dismiss()}
          disabled={restarting}
          onClick={() => setDismissed(version)}
        >
          <X size={14} />
        </IconButton>
      </div>
    </div>
  );
}

const COMMIT_TITLE = /^(\w+)(?:\(([^)]*)\))?!?:\s*(.*)$/;

export function BuildNotes() {
  const { getBuildNotesQuery } = useWorkspace().queries;
  const { data, error, isPending } = useQuery(getBuildNotesQuery());
  if (isPending) return <div className="flex items-center gap-2 text-subtext"><Spinner /> {m.settings_page_loading()}</div>;
  if (error) return <p role="alert" className="m-0 text-accent-red">{m.update_notes_failed({ error: error.message })}</p>;
  if (!data) return <p className="m-0 text-subtext">{m.update_notes_unavailable()}</p>;

  const groups = { features: [], fixes: [], other: [] } as Record<"features" | "fixes" | "other", { scope?: string; text: string }[]>;
  for (const title of data.commits) {
    const parsed = COMMIT_TITLE.exec(title);
    const group = parsed?.[1] === "feat" ? "features" : parsed?.[1] === "fix" ? "fixes" : "other";
    groups[group].push(parsed && group !== "other" ? { scope: parsed[2], text: parsed[3] } : { text: title });
  }
  const sections = [
    [groups.features, m.update_notes_features()],
    [groups.fixes, m.update_notes_fixes()],
    [groups.other, m.update_notes_other()],
  ] as const;

  return (
    <div className="flex flex-col gap-4 text-sm">
      <p className="m-0 text-subtext">
        {data.commits.length ? m.update_notes_since({ base: ltr(data.base) }) : m.update_notes_empty({ base: ltr(data.base) })}
      </p>
      {sections.map(([items, heading]) => items.length > 0 && (
        <section key={heading}>
          <h3 className="m-0 mb-1.5 text-sm font-medium text-text">{heading}</h3>
          <ul className="m-0 flex list-none flex-col gap-1 p-0">
            {items.map((item, index) => (
              <li key={index} dir="auto" className="text-text">
                {item.scope && <span className="text-subtext">{item.scope}: </span>}
                {item.text}
              </li>
            ))}
          </ul>
        </section>
      ))}
    </div>
  );
}
