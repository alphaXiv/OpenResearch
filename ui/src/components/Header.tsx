import { useContext, useEffect, useState } from "react";
import { WorkspaceDomContext } from "../WorkspaceDom";
import { useWorkspace } from "../workspace";
import { DirectionProvider } from "@base-ui/react/direction-provider";
import { Popover } from "@base-ui/react/popover";
import { formatForDisplay } from "@tanstack/react-hotkeys";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { UnexpectedBodyError } from "../typed";
import { isRecord } from "../workspaceState";
import { Bug, ChevronRight, PanelLeft, RefreshCw } from "lucide-react";

import { bugReportsOffered, bugReportUrl, copyScreenshot, devCheckoutQuery, type Screenshot } from "../bugReport";

import { appHotkeys } from "../hotkeys";
import { ltr } from "../i18n";
import { m } from "../paraglide/messages.js";
import { useRuntime } from "../RemoteRuntime";
import { mutApplyUpdate } from "../queries/settings";
import { setQueryDevtoolsOpen, useQueryDevtoolsOpen } from "./QueryDevtools";
import { BuildNotes, describeChanges, holdUpdateBanner, releaseNotesUrl, useRestartApp, useUpdateStatus } from "./UpdateBanner";
import { BrandMark } from "./Wordmark";
import { Badge, Button, IconButton, Switch, Tooltip } from "./ui";

/** The same box whether the sidebar is open or closed, so the toggle never moves under the pointer. */
export function SidebarToggle({ open, onClick, className }: { open: boolean; onClick: () => void; className?: string }) {
  const label = open ? m.header_hide_sidebar() : m.chat_panel_show_sidebar();
  return (
    <Tooltip interactive content={`${label} (${formatForDisplay(appHotkeys["sidebar.toggle"].hotkey ?? [])})`} className={`sidebar-toggle rounded-md ${className ?? ""}`}>
      <IconButton aria-label={label} aria-expanded={open} onClick={onClick}>
        <PanelLeft size={18} />
      </IconButton>
    </Tooltip>
  );
}

export function RailHeader({ onCollapse }: { onCollapse?: () => void }) {
  return (
    <div className="rail-brand mac-titlebar-spacer flex h-12 shrink-0 items-center gap-1.5 ps-2.5 pe-2 max-md:ps-1 mac-titlebar:h-titlebar mac-titlebar:ps-[calc(var(--spacing-titlebar-toggle)+2.375rem)]">
      {/* The macOS app keeps one toggle beside the traffic lights for both states. */}
      {onCollapse && <SidebarToggle open onClick={onCollapse} className="mac-titlebar:hidden" />}
      <Brand />
    </div>
  );
}

/** The logo and name, marked when this isn't a stable release; hovering shows the version and its update state. */
function Brand() {
  const { portalContainer } = useContext(WorkspaceDomContext);

  const workspace = useWorkspace();
  const { showFormDialog } = workspace.dialogs;

  const runtime = useRuntime();
  const { status } = useUpdateStatus(runtime.kind === "local");
  const restart = useRestartApp(status);
  const [checking, setChecking] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [open, setOpen] = useState(false);
  // Hidden while the window screenshots itself for a bug report.
  const [capturing, setCapturing] = useState(false);
  const canary = status?.current.startsWith("canary-") ?? false;
  const dev = !canary && runtime.buildChannel === "development";
  const badge = canary ? m.settings_update_channel_canary() : dev ? m.header_dev_badge() : null;

  useEffect(() => {
    if (!open) return;
    holdUpdateBanner(true);
    return () => holdUpdateBanner(false);
  }, [open]);

  const check = () => {
    setChecking(true);
    setError(null);
    mutApplyUpdate.runWithOptions(workspace, {
      onError: (e) => setError(e instanceof Error ? e.message : String(e)),
      onSettled: () => setChecking(false),
    });
  };
  const busy = checking || restart.restarting;
  const action = !status ? null
    : status.restartRequired && status.canRestart ? { label: restart.restarting ? m.update_banner_restarting() : m.update_banner_restart(), run: restart.restart }
      : status.selfUpdates ? { label: checking ? m.chat_working() : status.updateAvailable ? m.settings_update_now() : m.settings_check_now(), run: check }
        : null;
  const currentTag = status && !canary && !dev ? `v${status.current}` : null;
  const changes = status && (status.updateAvailable || status.restartRequired) ? describeChanges(status.changes) : null;
  const shownError = restart.error ? m.update_banner_restart_failed({ error: restart.error }) : error;

  return (
    <DirectionProvider direction={document.documentElement.dir === "rtl" ? "rtl" : "ltr"}>
      <Popover.Root open={open} onOpenChange={setOpen}>
        <Popover.Trigger
          openOnHover
          delay={300}
          closeDelay={150}
          type="button"
          aria-label={badge ? `OpenResearch ${badge}` : "OpenResearch"}
          className="flex min-w-0 items-center gap-1.5 rounded-sm text-sm font-medium text-text outline-none focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus focus-visible:outline-offset-2"
        >
          <span className="size-4.5 shrink-0"><BrandMark fill={dev ? "var(--accent-orange)" : undefined} /></span>
          {/* The name wraps onto a clipped second line when it can't fit whole, leaving the logo and badge. */}
          <span className="flex h-5 min-w-0 flex-row-reverse flex-wrap content-start items-center justify-end overflow-hidden">
            {badge ? <Badge size="small" className="shrink-0">{badge}</Badge> : <span />}
            <span className={`whitespace-nowrap ${badge ? "me-1.5" : ""}`}>OpenResearch</span>
          </span>
        </Popover.Trigger>
        <Popover.Portal container={portalContainer}>
          <Popover.Positioner side="bottom" align="start" sideOffset={6} collisionPadding={8} className="z-50">
            <Popover.Popup aria-label="OpenResearch" className={`${import.meta.env.DEV ? "w-[36rem]" : "w-max"} ${capturing ? "opacity-0" : ""} min-w-56 max-w-[calc(100vw-1rem)] rounded-lg border border-border bg-background p-3 text-sm text-text shadow-menu outline-none`}>
              <dl className="m-0 grid grid-cols-[auto_minmax(0,1fr)] items-center gap-x-4 gap-y-2">
                <dt className="text-subtext">{m.settings_page_version()}</dt>
                <dd className="m-0 flex items-center justify-between gap-3">
                  <span className="truncate">{ltr(status?.current ?? runtime.version)}</span>
                  {canary
                    ? <button type="button" className="shrink-0 cursor-pointer text-subtext underline" onClick={() => showFormDialog(m.update_notes_title(), () => <BuildNotes />)}>{m.update_notes_open()}</button>
                    : currentTag && <ReleaseNotesLink tag={currentTag} />}
                </dd>
                {status && <>
                  <dt className="text-subtext">{m.settings_page_latest()}</dt>
                  <dd className="m-0 flex items-center justify-between gap-3">
                    <span className="truncate">{ltr(status.latest ?? "—")}</span>
                    {status.updateAvailable && status.latestTag && <ReleaseNotesLink tag={status.latestTag} />}
                    {action && <Button size="small" disabled={busy} onClick={action.run}>{action.label}</Button>}
                  </dd>
                </>}
              </dl>
              {changes && <p className="mt-2 mb-0 text-subtext">{changes}</p>}
              {shownError && <p role="alert" className="mt-2 mb-0 text-accent-red">{shownError}</p>}
              {bugReportsOffered(runtime, status) && (
                <ReportBug version={status?.build ?? runtime.version} onCapturing={setCapturing} onReported={() => setOpen(false)} />
              )}
              {import.meta.env.DEV && <>
                <DevCommit />
                <DevtoolsSwitch />
              </>}
            </Popover.Popup>
          </Popover.Positioner>
        </Popover.Portal>
      </Popover.Root>
    </DirectionProvider>
  );
}

function ReportBug({ version, onCapturing, onReported }: { version: string; onCapturing: (capturing: boolean) => void; onReported: () => void }) {
  const workspace = useWorkspace();
  const queryClient = useQueryClient();
  // Fetched ahead, since probing the machine and looking up the pull request take a moment.
  useQuery(workspace.queries.getLocalMachineQuery());
  useQuery({ ...devCheckoutQuery, enabled: import.meta.env.DEV });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const report = async () => {
    setError(null);
    setBusy(true);
    const failure = (e: unknown) => e instanceof Error ? e : new Error(String(e));
    // Read fresh: another checkout may have just flipped the shared switch.
    const settings = await queryClient.fetchQuery({ ...workspace.queries.getBugReportsQuery(), staleTime: 0 }).catch(failure);
    if (settings instanceof Error) {
      setBusy(false);
      setError(settings.message);
      return;
    }
    const [machine, checkout] = await Promise.all([
      queryClient.fetchQuery(workspace.queries.getLocalMachineQuery()).catch(failure),
      import.meta.env.DEV ? queryClient.fetchQuery(devCheckoutQuery).catch(failure) : null,
    ]);

    // Only the macOS window takes screenshots and opens links for the page; the team reports from Macs.
    const macWindow = window.ipc && navigator.platform.startsWith("Mac") ? window.ipc : null;
    let screenshot: Screenshot = { copied: false, error: null };
    if (macWindow) {
      onCapturing(true);
      await new Promise((painted) => requestAnimationFrame(() => requestAnimationFrame(painted)));
      const copied = await copyScreenshot(macWindow);
      onCapturing(false);
      if (!copied) {
        setBusy(false);
        setError(m.header_report_bug_no_answer());
        return;
      }
      screenshot = copied;
    }

    const url = bugReportUrl({ linear: settings.linear, version, screenshot, machine, checkout });
    // The awaits above spend the click WebKit would let open a pop-up, so the window opens it.
    if (macWindow) macWindow.postMessage(`open:${url}`);
    else window.open(url, "_blank", "noreferrer");
    setBusy(false);
    onReported();
  };

  return (
    <div className="mt-3 flex flex-col gap-2 border-t border-border pt-3">
      <Button size="small" className="self-start" disabled={busy} onClick={() => void report()}>
        <Bug size={14} aria-hidden="true" />
        {m.header_report_bug()}
      </Button>
      {error && <p role="alert" className="m-0 break-words text-accent-red">{error}</p>}
    </div>
  );
}

function ReleaseNotesLink({ tag }: { tag: string }) {
  return (
    <a href={releaseNotesUrl(tag)} target="_blank" rel="noreferrer" className="shrink-0 text-subtext underline">
      {m.settings_release_notes()}
    </a>
  );
}

function DevtoolsSwitch() {
  const open = useQueryDevtoolsOpen();
  const label = m.header_query_devtools();
  return (
    <div className="mt-3 flex items-center justify-between gap-3 border-t border-border pt-3">
      <span className="text-subtext">{label}</span>
      <Switch checked={open} aria-label={label} onClick={() => setQueryDevtoolsOpen(!open)} />
    </div>
  );
}

type Commit = { id: string; ref: string; description: string };
const isCommit = (value: unknown): value is Commit =>
  isRecord(value) && typeof value.id === "string" && typeof value.ref === "string" && typeof value.description === "string";

/** The dev server's checkout, so windows launched from different worktrees can be told apart. */
function DevCommit() {
  const commit = useQuery({
    queryKey: ["dev-commit"],
    queryFn: async (): Promise<Commit> => {
      const res = await fetch("/__dev/commit", { headers: { accept: "application/json" } });
      const body: unknown = await res.json();
      if (!res.ok) throw new Error(isRecord(body) && typeof body.error === "string" ? body.error : `/__dev/commit failed with HTTP ${res.status}`);
      if (!isCommit(body)) throw new UnexpectedBodyError("/__dev/commit", body);
      return body;
    },
  });
  const refreshLabel = m.header_dev_commit_refresh();

  const description = commit.data?.description ?? "";
  const newline = description.indexOf("\n");
  const title = newline === -1 ? description : description.slice(0, newline);
  const body = newline === -1 ? "" : description.slice(newline + 1).trim();

  return (
    <div className="mt-3 flex flex-col gap-2 border-t border-border pt-3">
      <div className="flex items-center gap-3">
        <span className="text-subtext">{m.header_dev_commit()}</span>
        {commit.data && <span className="min-w-0 truncate font-mono text-xs text-subtext">{ltr([commit.data.id, commit.data.ref].filter(Boolean).join(" "))}</span>}
        <IconButton size="small" className="ms-auto" aria-label={refreshLabel} disabled={commit.isFetching} onClick={() => commit.refetch()}>
          <RefreshCw size={14} className={commit.isFetching ? "animate-spin" : undefined} />
        </IconButton>
      </div>
      {commit.error && <p role="alert" className="m-0 break-words text-accent-red">{commit.error.message}</p>}
      {commit.data && <details className="group/commit">
        <summary className="flex cursor-pointer list-none items-center gap-1.5 rounded-sm focus-visible:outline-2 focus-visible:outline-focus [&::-webkit-details-marker]:hidden">
          <ChevronRight size={14} className="shrink-0 text-subtext group-open/commit:rotate-90 rtl:-scale-x-100" aria-hidden="true" />
          <span className="min-w-0 truncate group-open/commit:whitespace-normal group-open/commit:break-words">{title || <span className="text-subtext">{m.header_dev_commit_undescribed()}</span>}</span>
        </summary>
        {body && <pre tabIndex={0} className="m-0 mt-2 max-h-64 rounded-sm outline-none focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus overflow-y-auto whitespace-pre-wrap break-words font-mono text-xs text-subtext">{body}</pre>}
      </details>}
    </div>
  );
}
