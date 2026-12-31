import { WorkspaceDomContext } from "@/components/ui/WorkspaceDom";
import { Activity, useCallback, useEffect, useRef, useState } from "react";
import { QueryClientProvider, useQueries, useQuery, type QueryClient } from "@tanstack/react-query";
import { RouterProvider, useRouterState } from "@tanstack/react-router";
import { createDialogs } from "@/components/ui/dialogs";
import { createWorkspace, WorkspaceContext, type CompactionSettingsGuard } from "@/hooks/useWorkspace";
import { createQueryClient } from "@/api/client";
import { createWorkspaceRouter } from "@/router";
import { MachineSelectionContext } from "@/hooks/useMachines";
import { askBeforeClosing, restartOnceAgreed } from "./closeDialog";
import { QueryDevtools } from "./QueryDevtools";
import { ServerStopped, UpdateHandoff } from "./UpdateBanner";
import { Shell } from "@/components/sidebar/Shell";
import { Spinner } from "@/components/ui";
import { showAlert } from "@/utils/showAlert";
import { withAppUpdate } from "./WorkspaceConnection";
import { mutCreateRemoteSession, mutStartRemoteHost, mutUpdateRemote } from "@/mutations/settings";
import { markFinishedChatsUnread } from "@/queries/chat";
import { sessionPollMs, takeResumedConnect, usable } from "./RemoteRuntime";
import { showRemoteHostDialog } from "@/components/settings/RemoteHostDialog";
import { defaultLocalName } from "@/utils/localMachine";
import { Laptop, Monitor } from "lucide-react";
import { autoDir } from "@/utils/i18n";
import type { RemoteSessionInfo, RestartReq } from "@/api/api.gen";
import { getThemePreference } from "@/utils/theme";
import { m } from "@/paraglide/messages.js";
import { getLocale } from "@/paraglide/runtime.js";
import { isRecord, parseDestination, type SettingsSection } from "@/utils/workspaceState";
import { compactionGuards, confirmCompactionDiscard } from "@/utils/compactionSettings";

const HIDDEN_MACHINES_KEY = "orx:hidden-machines";

function readHiddenMachines(): Set<string> {
  try {
    const stored: unknown = JSON.parse(localStorage.getItem(HIDDEN_MACHINES_KEY) ?? "[]");
    return new Set(Array.isArray(stored) ? stored.filter((key: unknown): key is string => typeof key === "string") : []);
  } catch {
    return new Set();
  }
}

function writeHiddenMachines(next: ReadonlySet<string>) {
  try {
    localStorage.setItem(HIDDEN_MACHINES_KEY, JSON.stringify([...next]));
  } catch {}
}

function createMachine(queryClient: QueryClient, id: string, initialLocation = "/") {
  const workspace = createWorkspace(
    createDialogs(),
    `${id}:${crypto.randomUUID()}`,
    id === "local" ? "" : `/_orx/workspaces/${encodeURIComponent(id)}`,
    queryClient,
    id,
  );
  const elementId = (name: string) => `${workspace.identity}-${name}`;
  return {
    id,
    workspace,
    router: createWorkspaceRouter(workspace, initialLocation),
    dom: { portalContainer: document.createElement("div"), id: elementId },
    paneDom: { portalContainer: document.createElement("div"), id: elementId },
  };
}

type Machine = ReturnType<typeof createMachine>;

function browserLocation() {
  const target = new URL(location.href);
  target.searchParams.delete("machine");
  return target.pathname + target.search + target.hash;
}

function historyMachine(state: unknown = window.history.state) {
  if (isRecord(state) && typeof state.machine === "string") return state.machine;
  return new URL(location.href).searchParams.get("machine") ?? "local";
}

function historyIndex(state: unknown = window.history.state) {
  return isRecord(state) && typeof state.index === "number" && Number.isInteger(state.index) ? state.index : null;
}

function MachinePane({ machine, open }: { machine: Machine; open: boolean }) {
  const { paneDom } = machine;
  const attachPortals = useCallback((element: HTMLDivElement | null) => {
    element?.append(paneDom.portalContainer);
  }, [paneDom]);

  return (
    <WorkspaceContext value={machine.workspace}>
      <WorkspaceDomContext value={paneDom}>
        <div className="h-full" data-machine={machine.id} hidden={!open} inert={!open}>
          <Activity mode={open ? "visible" : "hidden"}>
            <RouterProvider router={machine.router} />
            {import.meta.env.DEV && <QueryDevtools />}
          </Activity>
          <div ref={attachPortals} />
        </div>
      </WorkspaceDomContext>
    </WorkspaceContext>
  );
}

function MachineLayer({
  machine,
  streaming,
  connections,
  replace,
}: {
  machine: Machine;
  streaming: boolean;
  connections: number | undefined;
  replace: () => void;
}) {
  const { workspace, dom } = machine;
  const [streamed, setStreamed] = useState(streaming);
  if (streaming && !streamed) setStreamed(true);
  useEffect(() => {
    if (!streamed) return undefined;
    const stops = [markFinishedChatsUnread(workspace), workspace.events.connect()];
    return () => stops.forEach((stop) => stop());
  }, [workspace, streamed]);
  const { DialogManager } = workspace.dialogs;
  const attachPortals = useCallback(
    (element: HTMLDivElement | null) => {
      element?.append(dom.portalContainer);
    },
    [dom],
  );

  useEffect(
    () => workspace.subscribeReplacement(replace),
    [workspace, replace],
  );

  useEffect(() => {
    if (!streaming) return;
    void workspace.persistence.globalWorkspaceWriter.resume();
    workspace.projects.resumeSaves();
  }, [workspace, streaming, connections]);

  return (
    <WorkspaceContext value={workspace}>
      <WorkspaceDomContext value={dom}>
        <DialogManager />
        <div ref={attachPortals} />
      </WorkspaceDomContext>
    </WorkspaceContext>
  );
}

function MachineWorkspaces({
  local,
  replaceLocal,
}: {
  local: Machine;
  replaceLocal: () => void;
}) {
  const owner = local.workspace;
  const [workspaces, setWorkspaces] = useState(
    () => new Map([["local", local]]),
  );
  const [requested] = useState(historyMachine);
  const [openId, setOpenId] = useState("local");
  const [restoring, setRestoring] = useState(requested !== "local");
  const restoringRef = useRef(restoring);
  restoringRef.current = restoring;
  const [placeholder] = useState(() => location.pathname === "/remote-launch");
  useEffect(() => {
    const flush = () => {
      for (const { workspace } of workspaces.values())
        void workspace.persistence.globalWorkspaceWriter.flush(true);
    };
    window.addEventListener("pagehide", flush);
    return () => window.removeEventListener("pagehide", flush);
  }, [workspaces]);
  const ownerRuntime = useQuery(owner.queries.getRuntimeQuery());
  const oneMachine = ownerRuntime.data?.kind !== "local";
  const localReachable = !oneMachine || (ownerRuntime.data?.kind === "ssh" && usable(ownerRuntime.data.session.status));
  const sessionsQuery = useQuery({
    ...owner.queries.listRemoteSessionsQuery(),
    enabled: !oneMachine,
    refetchInterval: ({ state: { status, data } }) => status === "error" ? 2_000 : sessionPollMs(...data ?? []),
    refetchIntervalInBackground: true,
  });
  const savedHostsQuery = useQuery({
    ...owner.queries.listRemoteHostsQuery(),
    enabled: !oneMachine,
  });
  useEffect(() => {
    const host = takeResumedConnect();
    if (host) showRemoteHostDialog(owner.dialogs, { initialHost: host, onboarding: true });
  }, [owner]);
  const remotes = [...workspaces.values()].filter(({ id }) => id !== "local");
  const appUpdates = useQueries({
    queries: remotes.map(({ workspace }) => ({ ...workspace.queries.getUpdateStatusQuery(), enabled: false })),
  });
  const sessions = (sessionsQuery.data ?? []).map((session) =>
    withAppUpdate(session, appUpdates[remotes.findIndex(({ id }) => id === session.id)]?.data));
  const savedHosts = savedHostsQuery.data ?? [];
  const hosts = savedHosts.map((saved) => saved.host);
  const machineNames = useQuery(owner.queries.getUiStateQuery()).data?.machineNames;
  const localHardware = useQuery(owner.queries.getLocalMachineQuery()).data;
  const localName = oneMachine ? m.projects_local() : defaultLocalName(localHardware);
  const machineName = (key: string) => machineNames?.[key] ?? (key === "local" ? localName : key);
  const [hiddenMachines, setHiddenMachines] = useState<ReadonlySet<string>>(readHiddenMachines);
  const [settingsMachine, updateSettingsMachine] = useState<string | null>(null);
  const workspacesRef = useRef(workspaces);
  workspacesRef.current = workspaces;
  const sessionsRef = useRef(sessions);
  sessionsRef.current = sessions;
  const openMachine = workspaces.get(openId) ?? local;
  const openMachineRef = useRef(openMachine);
  openMachineRef.current = openMachine;
  const settingsNavigationRef = useRef(0);
  const allCompactionGuards = useCallback(() => {
    const guards = new Set<CompactionSettingsGuard>();
    for (const workspace of [owner, ...[...workspacesRef.current.values()].map((machine) => machine.workspace)]) {
      for (const guard of compactionGuards(workspace)) guards.add(guard);
    }
    return guards;
  }, [owner]);
  useEffect(() => {
    const warn = (event: BeforeUnloadEvent) => {
      if (![...allCompactionGuards()].some((guard) => guard.dirty || guard.saving)) return;
      event.preventDefault();
    };
    window.addEventListener("beforeunload", warn);
    return () => window.removeEventListener("beforeunload", warn);
  }, [allCompactionGuards]);
  const confirmMachineChange = useCallback(async (id: string) => {
    if (id === openMachineRef.current.id) return true;
    return confirmCompactionDiscard(
      allCompactionGuards(),
      openMachineRef.current.workspace.dialogs.showConfirmDialog,
    );
  }, [allCompactionGuards]);
  const setSettingsMachine = useCallback(async (host: string | null) => {
    if (host === settingsMachine) return true;
    if (!await confirmCompactionDiscard(
      allCompactionGuards(),
      openMachineRef.current.workspace.dialogs.showConfirmDialog,
    )) return false;
    updateSettingsMachine(host);
    return true;
  }, [allCompactionGuards, settingsMachine]);
  const openPathname = useRouterState({ router: openMachine.router, select: (state) => state.location.pathname });

  useEffect(() => {
    if (settingsMachine && savedHostsQuery.isSuccess && !hosts.includes(settingsMachine)) {
      updateSettingsMachine(null);
    }
  }, [hosts, savedHostsQuery.isSuccess, settingsMachine]);

  const unhideMachine = useCallback((key: string) => {
    setHiddenMachines((current) => {
      if (!current.has(key)) return current;
      const next = new Set(current);
      next.delete(key);
      writeHiddenMachines(next);
      return next;
    });
  }, []);

  async function connectBackground(host: string, href?: string) {
    unhideMachine(host);
    const stopped = sessionsRef.current.find((entry) => entry.host === host && entry.status === "disconnected" && entry.canStartNewHost);
    const stoppedMachine = stopped && workspacesRef.current.get(stopped.id);
    const session = stoppedMachine
      ? await mutStartRemoteHost.runAsHeadlessPromise(stoppedMachine.workspace, {})
      : await mutCreateRemoteSession.runAsHeadlessPromise(owner, host, {
        theme: getThemePreference(),
        locale: getLocale(),
      }, {});
    // A poll already in flight predates the session and would close its workspace.
    const sessionsKey = owner.queries.listRemoteSessionsQuery().queryKey;
    await owner.queryClient.cancelQueries({ queryKey: sessionsKey });
    owner.setScopedQueryData(sessionsKey, (current) => [
      ...(current ?? []).filter((entry) => entry.id !== session.id),
      session,
    ]);
    const existing = workspacesRef.current.get(session.id);
    if (existing && href) void existing.router.navigate({ href });
    setWorkspaces((current) =>
      current.has(session.id)
        ? current
        : new Map(current).set(session.id, createMachine(owner.queryClient, session.id, href)),
    );
    return session;
  }

  async function setMachineVisible(key: string, visible: boolean) {
    setHiddenMachines((current) => {
      const has = current.has(key);
      if (visible ? !has : has) return current;
      const next = new Set(current);
      if (visible) next.delete(key);
      else next.add(key);
      writeHiddenMachines(next);
      return next;
    });
    if (visible && key !== "local") {
      const existing = sessionsRef.current.find((entry) => entry.host === key);
      if (!existing || (existing.status === "disconnected" && !existing.canStartNewHost && !existing.needsUser)) {
        await connectBackground(key);
      }
    }
  }

  const showAllMachines = useCallback(() => {
    setHiddenMachines((current) => {
      if (current.size === 0) return current;
      const next = new Set<string>();
      writeHiddenMachines(next);
      return next;
    });
  }, []);

  const openMachineSettings = useCallback(async (host: string | null, section: SettingsSection = "agents") => {
    if (!await setSettingsMachine(host)) return;
    const paneProject = (machine: Machine) => parseDestination(machine.router.state.location.pathname)?.projectId;
    const showSettings = async (machine: Machine, projectId: string) => {
      if (!await confirmMachineChange(machine.id)) return;
      const href = `/projects/${encodeURIComponent(projectId)}/settings/${section}`;
      const generation = ++settingsNavigationRef.current;
      void machine.router.navigate({ href }).then(() => {
        if (settingsNavigationRef.current !== generation) return;
        if (machine.router.state.location.pathname !== href) return;
        setOpenId(machine.id);
        if (machine === local) {
          const landed = parseDestination(local.router.state.location.pathname);
          if (landed?.kind === "settings" && landed.section === section) {
            local.workspace.requests.settingsView.send(section);
          }
        }
      }).catch((error) => {
        if (settingsNavigationRef.current === generation) {
          showAlert(error instanceof Error ? error.message : String(error), "error");
        }
      });
    };

    const projectId = openMachineRef.current === local ? paneProject(local) : undefined;
    if (projectId) {
      await showSettings(local, projectId);
      return;
    }

    try {
      const activity = await local.workspace.queryClient.query({ ...local.workspace.queries.listProjectActivityQuery(), staleTime: 0 });
      const latest = activity.reduce<(typeof activity)[number] | undefined>((current, item) =>
        !current || item.lastActivityAt > current.lastActivityAt ? item : current, undefined);
      if (latest) {
        await showSettings(local, latest.projectId);
        return;
      }

      const session = sessionsRef.current.find((entry) => entry.host === host);
      for (const machine of [openMachineRef.current, session && workspacesRef.current.get(session.id)]) {
        const paneProjectId = machine && machine !== local ? paneProject(machine) : undefined;
        if (machine && paneProjectId) {
          await showSettings(machine, paneProjectId);
          return;
        }
      }
      local.workspace.requests.settingsView.send(section);
    } catch (error) {
      showAlert(error instanceof Error ? error.message : String(error), "error");
    }
  }, [local, setSettingsMachine, confirmMachineChange]);

  async function open(id: string, href: string, replace = false) {
    settingsNavigationRef.current += 1;
    if (!await confirmMachineChange(id)) return;
    const session = sessions.find((entry) => entry.id === id);
    if (session?.status === "disconnected" && !session.needsUser) {
      const reconnected = await connectBackground(session.host, href);
      if (!await confirmMachineChange(reconnected.id)) return;
      setOpenId(reconnected.id);
      return;
    }
    const machine = workspacesRef.current.get(id);
    if (!machine) throw new Error(m.remote_machine_disconnected());
    void machine.router.navigate({ href, replace });
    setOpenId(id);
  }

  const updateStarted = useRef(new Set<string>());
  const [updating, setUpdating] = useState<ReadonlySet<string>>(new Set());

  const askBeforeStoppingUnlisted = (host: string, reason: string) => new Promise<RestartReq | null>((resolve) => {
    owner.dialogs.showConfirmDialog({
      title: m.close_pending_title(),
      description: `${reason} ${m.remote_update_stops_unlisted({ host: autoDir(machineName(host)) })}`,
      confirmLabel: m.update_banner_restart(),
      onConfirm: () => resolve({ stopAgents: true, stopSessions: true }),
      onCancel: () => resolve(null),
    });
  });

  async function updateMachine({ id, host, status, error }: RemoteSessionInfo) {
    const machine = oneMachine ? local : workspaces.get(id);
    if (!machine || updateStarted.current.has(id)) return;

    const { workspace } = machine;
    const update = (stop: RestartReq) => mutUpdateRemote.runAsHeadlessPromise(workspace, stop, {});
    const setRestarting = (restarting: boolean) => setUpdating((current) => {
      const next = new Set(current);
      if (restarting) next.add(id);
      else next.delete(id);
      return next;
    });

    updateStarted.current.add(id);
    try {
      if (status === "connected") {
        const target = { machine: workspace, open: (href: string) => void open(machine.id, href) };
        const retired = () => workspacesRef.current.get(machine.id) !== machine;
        await restartOnceAgreed(owner.dialogs, target, { restart: update, retired, setRestarting });
        return;
      }

      let refusal = error;
      if (!refusal) {
        setRestarting(true);
        try {
          await update({});
          return;
        } catch (failure) {
          const runtime = await workspace.queryClient.query({ ...workspace.queries.getRuntimeQuery(), staleTime: 0 }).catch(() => null);
          refusal = runtime?.kind === "ssh" && runtime.session.status === "needsUpdate" ? runtime.session.error : null;
          if (!refusal) throw failure;
          setRestarting(false);
        }
      }

      const stop = await askBeforeStoppingUnlisted(host, refusal);
      if (!stop) return;
      setRestarting(true);
      await update(stop);
    } catch (failure) {
      showAlert(failure instanceof Error ? failure.message : String(failure), "error");
    } finally {
      updateStarted.current.delete(id);
      setRestarting(false);
    }
  }

  useEffect(() => {
    const openPath = (event: Event) => {
      if (!(event instanceof CustomEvent)) return;
      const href: unknown = event.detail;
      if (typeof href !== "string") return;
      void (async () => {
        if (!await confirmMachineChange("local")) return;
        void local.router.navigate({ href });
        setOpenId("local");
      })();
    };
    window.addEventListener("orx:open-path", openPath);
    return () => window.removeEventListener("orx:open-path", openPath);
  }, [local, confirmMachineChange]);

  useEffect(() => {
    const closeRequest = (event: WindowEventMap["orx:close-request"]) => {
      askBeforeClosing(local.workspace.dialogs, event.detail, {
        machine: local.workspace,
        open: (href) => {
          void (async () => {
            if (!await confirmMachineChange("local")) return;
            void local.router.navigate({ href });
            setOpenId("local");
          })();
        },
      });
    };
    window.addEventListener("orx:close-request", closeRequest);
    return () => window.removeEventListener("orx:close-request", closeRequest);
  }, [local, confirmMachineChange]);

  useEffect(() => {
    setWorkspaces((current) =>
      current.get("local") === local
        ? current
        : new Map(current).set("local", local),
    );
  }, [local]);

  useEffect(() => {
    if (!sessionsQuery.data || placeholder) return;
    const restoringNow = restoringRef.current;
    const live = new Set(sessionsQuery.data.map((session) => session.id));
    setWorkspaces((current) => {
      const kept = new Map(
        [...current].filter(([id]) => id === "local" || live.has(id)),
      );
      for (const id of live) {
        if (!kept.has(id)) kept.set(id, createMachine(owner.queryClient, id, restoringNow && id === requested ? browserLocation() : "/"));
      }
      return kept.size === current.size && [...kept.keys()].every((id) => current.has(id)) ? current : kept;
    });
    setOpenId((id) => (id === "local" || live.has(id) ? id : "local"));
  }, [sessionsQuery.data, placeholder, owner.queryClient, requested]);

  const mounted = useRef(workspaces);
  useEffect(() => {
    for (const [id, { workspace }] of mounted.current)
      if (!workspaces.has(id)) workspace.replaceWorkspace();
    mounted.current = workspaces;
  }, [workspaces]);

  const historyIndexRef = useRef(historyIndex() ?? 0);
  const revertingPopRef = useRef(false);
  const pendingPopRef = useRef(false);

  useEffect(() => {
    if (!restoring) return;
    const failed = ownerRuntime.isError || sessionsQuery.isError || (ownerRuntime.isSuccess && oneMachine);
    if (!failed && !sessionsQuery.data) return;
    if (sessionsQuery.data?.some((entry) => entry.id === requested)) {
      window.history.replaceState({ machine: requested, index: historyIndexRef.current }, "", browserLocation());
      setOpenId(requested);
    } else window.history.replaceState({ machine: "local", index: historyIndexRef.current }, "", "/");
    setRestoring(false);
  }, [requested, restoring, sessionsQuery.data, sessionsQuery.isError, ownerRuntime.isError, ownerRuntime.isSuccess, oneMachine]);

  useEffect(() => {
    if (restoring) return undefined;
    const { router } = openMachine;
    const publish = (replace: boolean) => {
      const target = new URL(router.history.location.href, location.href);
      if (target.href === location.href && historyMachine() === openId) {
        if (historyIndex() === null) {
          window.history.replaceState({ machine: openId, index: historyIndexRef.current }, "", target);
        }
        return;
      }
      if (!replace) historyIndexRef.current += 1;
      window.history[replace ? "replaceState" : "pushState"]({ machine: openId, index: historyIndexRef.current }, "", target);
    };
    publish(false);
    return router.history.subscribe(({ action }) => publish(action.type !== "PUSH"));
  }, [restoring, openMachine, openId]);

  useEffect(() => {
    const pop = () => {
      settingsNavigationRef.current += 1;
      const poppedIndex = historyIndex();
      if (revertingPopRef.current) {
        revertingPopRef.current = false;
        if (poppedIndex !== null) historyIndexRef.current = poppedIndex;
        return;
      }
      if (pendingPopRef.current) return;
      const previousIndex = historyIndexRef.current;
      const { current } = openMachineRef;
      const currentHref = current.router.history.location.href;
      const currentUrl = new URL(currentHref, location.href);
      const machine = workspacesRef.current.get(historyMachine());
      const target = machine?.id ?? "local";
      const nextLocation = browserLocation();
      if (target === current.id && nextLocation === currentHref) {
        if (poppedIndex !== null) historyIndexRef.current = poppedIndex;
        return;
      }
      const guards = allCompactionGuards();
      const applyPop = () => {
        const finalIndex = historyIndex();
        const finalMachine = workspacesRef.current.get(historyMachine());
        const finalLocation = browserLocation();
        if (finalIndex !== null) historyIndexRef.current = finalIndex;
        if (!finalMachine) {
          void local.router.navigate({ href: "/", replace: true });
          setOpenId("local");
          return;
        }
        void finalMachine.router.navigate({ href: finalLocation, replace: true });
        setOpenId(finalMachine.id);
      };
      if (![...guards].some((guard) => guard.dirty || guard.saving)) {
        applyPop();
        return;
      }
      pendingPopRef.current = true;
      void (async () => {
        let confirmed = false;
        try {
          confirmed = await confirmCompactionDiscard(
            guards,
            current.workspace.dialogs.showConfirmDialog,
          );
        } finally {
          pendingPopRef.current = false;
        }
        if (!confirmed) {
          const liveIndex = historyIndex();
          if (liveIndex !== null) {
            const delta = previousIndex - liveIndex;
            if (delta !== 0) {
              revertingPopRef.current = true;
              window.history.go(delta);
            }
            return;
          }
          window.history.replaceState({ machine: current.id, index: previousIndex }, "", currentUrl);
          return;
        }
        applyPop();
      })();
    };
    window.addEventListener("popstate", pop);
    return () => window.removeEventListener("popstate", pop);
  }, [local, allCompactionGuards]);

  if (restoring)
    return (
      <main className="app flex h-full flex-col items-center justify-center gap-3 bg-background text-text">
        <Spinner />
      </main>
    );

  return (
    <MachineSelectionContext
      value={{
        owner,
        openRoute: { machine: openId, pathname: openPathname },
        sessions,
        savedHosts,
        hosts,
        machineName,
        LocalIcon: localHardware?.laptop ? Laptop : Monitor,
        hostsError: savedHostsQuery.error?.message ?? null,
        oneMachine,
        machines: [...workspaces].map(([id, machine]) => ({
          id,
          workspace: machine.workspace,
          router: machine.router,
          session: sessions.find((session) => session.id === id) ?? null,
        })),
        hiddenMachines,
        isMachineVisible: (key) => !hiddenMachines.has(key),
        setMachineVisible,
        showAllMachines,
        settingsMachine,
        setSettingsMachine,
        openMachineSettings,
        connectBackground,
        open,
        updating,
        updateMachine,
      }}
    >
      {!oneMachine && <UpdateHandoff workspace={owner} />}
      {!oneMachine && "__ORX_DESKTOP__" in window && <ServerStopped workspace={owner} />}
      <WorkspaceContext value={owner}>
        <WorkspaceDomContext value={local.dom}>
          <Shell runtime={placeholder ? null : ownerRuntime.data ?? null}>
            {[...workspaces].map(([id, machine]) => (
              <MachinePane key={machine.workspace.identity} machine={machine} open={id === openId} />
            ))}
          </Shell>
        </WorkspaceDomContext>
      </WorkspaceContext>
      {[...workspaces].map(([id, machine]) => {
        const session = sessions.find((session) => session.id === id);
        return (
          <MachineLayer
            key={machine.workspace.identity}
            machine={machine}
            streaming={!placeholder && (id === "local" ? localReachable : usable(session?.status ?? "disconnected"))}
            connections={session?.connections}
            replace={
              id === "local"
                ? replaceLocal
                : () =>
                    setWorkspaces((current) =>
                      new Map(current).set(id, createMachine(owner.queryClient, id)),
                    )
            }
          />
        );
      })}
    </MachineSelectionContext>
  );
}

export function Machines() {
  const [local, setLocal] = useState(() =>
    createMachine(
      createQueryClient(),
      "local",
      historyMachine() === "local" ? browserLocation() : "/",
    ),
  );
  return (
    <QueryClientProvider client={local.workspace.queryClient}>
      <MachineWorkspaces
        local={local}
        replaceLocal={() => setLocal((current) => createMachine(current.workspace.queryClient, "local"))}
      />
    </QueryClientProvider>
  );
}
