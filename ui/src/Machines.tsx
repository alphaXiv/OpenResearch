import { WorkspaceDomContext } from "./WorkspaceDom";
import { Activity, useCallback, useEffect, useRef, useState } from "react";
import { QueryClientProvider, useQuery, type QueryClient } from "@tanstack/react-query";
import { RouterProvider } from "@tanstack/react-router";
import { createWorkspace, WorkspaceContext } from "./workspace";
import { createQueryClient } from "./queries/client";
import { createWorkspaceRouter } from "./router";
import { MachineSelectionContext } from "./machineSelection";
import { askBeforeClosing } from "./closeDialog";
import { QueryDevtools } from "./components/QueryDevtools";
import { ServerStopped, UpdateHandoff } from "./components/UpdateBanner";
import { Button, Spinner } from "./components/ui";
import { mutCreateRemoteSession, mutStartRemoteHost } from "./queries/settings";
import { QueryEvents } from "./queries/Events";
import { usable } from "./RemoteRuntime";
import { defaultLocalName } from "./localMachine";
import { Laptop, Monitor } from "lucide-react";
import { getThemePreference } from "./theme";
import { m } from "./paraglide/messages.js";
import { getLocale } from "./paraglide/runtime.js";
import type { SettingsSection } from "./workspaceState";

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
    `${id}:${crypto.randomUUID()}`,
    id === "local" ? "" : `/_orx/workspaces/${encodeURIComponent(id)}`,
    queryClient,
  );
  return {
    id,
    workspace,
    router: createWorkspaceRouter(workspace, initialLocation),
  };
}

type Machine = ReturnType<typeof createMachine>;

const isSharedFileOpen = (href: string) => href.startsWith("/open?");

function browserLocation() {
  const target = new URL(location.href);
  target.searchParams.delete("machine");
  return target.pathname + target.search + target.hash;
}

function WorkspaceView({
  machine,
  active,
  streaming,
  replace,
}: {
  machine: Machine;
  active: boolean;
  streaming: boolean;
  replace: () => void;
}) {
  const { workspace, router, id } = machine;
  const [streamed, setStreamed] = useState(streaming);
  if (streaming && !streamed) setStreamed(true);
  const { DialogManager } = workspace.dialogs;
  const element = useRef<HTMLDivElement>(null);
  const [dom] = useState(() => ({
    portalContainer: document.createElement("div"),
    id: (name: string) => `${workspace.identity}-${name}`,
  }));
  const attachPortals = useCallback(
    (element: HTMLDivElement | null) => {
      element?.append(dom.portalContainer);
    },
    [dom],
  );
  const visited = useRef(false);

  useEffect(
    () => workspace.subscribeReplacement(replace),
    [workspace, replace],
  );
  useEffect(() => {
    if (!active) return;
    const publish = (replace: boolean) => {
      const target = new URL(router.history.location.href, location.href);
      target.searchParams.delete("machine");
      if (id !== "local") target.searchParams.set("machine", id);
      if (target.href !== location.href)
        window.history[replace ? "replaceState" : "pushState"](
          { machine: id },
          "",
          target,
        );
    };
    publish(false);
    const unsubscribe = router.history.subscribe(({ action }) =>
      publish(action.type !== "PUSH"),
    );
    const openPath = (event: Event) => {
      if (event instanceof CustomEvent && typeof event.detail === "string" && !isSharedFileOpen(event.detail))
        void router.navigate({ href: event.detail });
    };
    window.addEventListener("orx:open-path", openPath);
    let observer: MutationObserver | undefined;
    const focus = () => {
      if (element.current?.contains(document.activeElement)) {
        observer?.disconnect();
        return;
      }
      const trigger = element.current?.querySelector<HTMLElement>(
        "[data-machine-switcher]",
      );
      if (trigger) {
        trigger.focus({ preventScroll: true });
        observer?.disconnect();
      }
    };
    const frame = requestAnimationFrame(() => {
      if (visited.current || id !== "local") {
        observer = new MutationObserver(focus);
        if (element.current)
          observer.observe(element.current, { childList: true, subtree: true });
        focus();
      }
      visited.current = true;
    });
    return () => {
      unsubscribe();
      observer?.disconnect();
      cancelAnimationFrame(frame);
      window.removeEventListener("orx:open-path", openPath);
    };
  }, [active, router, id]);

  return (
    <WorkspaceContext value={workspace}>
      <WorkspaceDomContext value={dom}>
        <div
          ref={element}
          className="h-full"
          data-machine={id}
          hidden={!active}
          inert={!active}
        >
          <Activity mode={active ? "visible" : "hidden"}>
            <RouterProvider router={router} />
            <DialogManager />
            {import.meta.env.DEV && <QueryDevtools />}
          </Activity>
          <div ref={attachPortals} />
          {streamed && <QueryEvents />}
        </div>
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
  const [activeId, setActiveId] = useState("local");
  const [requested] = useState(() =>
    new URL(location.href).searchParams.get("machine"),
  );
  const [restoring, setRestoring] = useState(Boolean(requested));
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
  const canSwitch = ownerRuntime.data?.kind === "local";
  const localReachable = canSwitch || (ownerRuntime.data?.kind === "ssh" && usable(ownerRuntime.data.session.status));
  const sessionsQuery = useQuery({
    ...owner.queries.listRemoteSessionsQuery(),
    enabled: canSwitch,
    refetchInterval: 2_000,
    refetchIntervalInBackground: true,
  });
  const savedHostsQuery = useQuery({
    ...owner.queries.listRemoteHostsQuery(),
    enabled: canSwitch,
  });
  const sessions = sessionsQuery.data ?? [];
  const savedHosts = savedHostsQuery.data ?? [];
  const hosts = savedHosts.map((saved) => saved.host);
  const machineNames = useQuery(owner.queries.getUiStateQuery()).data?.machineNames;
  const localHardware = useQuery(owner.queries.getLocalMachineQuery()).data;
  const localName = canSwitch ? defaultLocalName(localHardware) : m.projects_local();
  const machineName = (key: string) => machineNames?.[key] ?? (key === "local" ? localName : key);
  const [hiddenMachines, setHiddenMachines] = useState<ReadonlySet<string>>(readHiddenMachines);
  const [settingsMachine, setSettingsMachine] = useState<string | null>(null);
  const workspacesRef = useRef(workspaces);
  workspacesRef.current = workspaces;
  const sessionsRef = useRef(sessions);
  sessionsRef.current = sessions;
  const activeIdRef = useRef(activeId);
  activeIdRef.current = activeId;

  useEffect(() => {
    if (settingsMachine && savedHostsQuery.isSuccess && !hosts.includes(settingsMachine)) {
      setSettingsMachine(null);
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
      if (!existing || (existing.status === "disconnected" && !existing.canStartNewHost)) {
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

  const openMachineSettings = useCallback((host: string | null, section: SettingsSection = "agents") => {
    setSettingsMachine(host);
    const showing = workspacesRef.current.get(activeIdRef.current) ?? local;
    showing.workspace.events.requestSettingsView(section);
  }, [local]);

  async function open(id: string, href: string) {
    const session = sessions.find((entry) => entry.id === id);
    if (session?.status === "disconnected") {
      const reconnected = await connectBackground(session.host, href);
      if (usable(reconnected.status)) setActiveId(reconnected.id);
      return;
    }
    const machine = workspacesRef.current.get(id);
    if (!machine) throw new Error(m.remote_machine_disconnected());
    void machine.router.navigate({ href });
    setActiveId(id);
  }

  useEffect(() => {
    const openShared = (event: Event) => {
      if (!(event instanceof CustomEvent) || typeof event.detail !== "string" || !isSharedFileOpen(event.detail)) return;
      setActiveId("local");
      void local.router.navigate({ href: event.detail });
    };
    window.addEventListener("orx:open-path", openShared);
    return () => window.removeEventListener("orx:open-path", openShared);
  }, [local]);

  useEffect(() => {
    const closeRequest = (event: Event) => {
      if (!(event instanceof CustomEvent)) return;
      const showing = workspaces.get(activeId) ?? local;
      askBeforeClosing(showing.workspace.dialogs, event.detail, {
        machine: local.workspace,
        open: (href) => {
          setActiveId("local");
          void local.router.navigate({ href });
        },
      });
    };
    window.addEventListener("orx:close-request", closeRequest);
    return () => window.removeEventListener("orx:close-request", closeRequest);
  }, [activeId, workspaces, local]);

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
    setActiveId((id) => (id === "local" || live.has(id) ? id : "local"));
  }, [sessionsQuery.data, placeholder, owner.queryClient, requested]);

  useEffect(() => {
    if (!restoring || !sessionsQuery.data || !requested) return;
    const match = sessionsQuery.data.find((entry) => entry.id === requested);
    if (match) {
      if (usable(match.status)) {
        setActiveId(requested);
      } else {
        window.history.replaceState(null, "", "/");
      }
      setRestoring(false);
    }
  }, [requested, restoring, sessionsQuery.data]);

  useEffect(() => {
    const pop = () => {
      const id = new URL(location.href).searchParams.get("machine") ?? "local";
      const machine = workspacesRef.current.get(id);
      if (!machine) return;
      void machine.router.navigate({ href: browserLocation(), replace: true });
      setActiveId(id);
    };
    window.addEventListener("popstate", pop);
    return () => window.removeEventListener("popstate", pop);
  }, []);

  if (restoring)
    return (
      <main className="app flex h-full flex-col items-center justify-center gap-3 bg-background text-text">
        {ownerRuntime.isPending || (canSwitch && sessionsQuery.isPending) ? (
          <Spinner />
        ) : (
          <>
            <p role="alert">
              {sessionsQuery.error?.message ??
                ownerRuntime.error?.message ??
                m.remote_machine_disconnected()}
            </p>
            <Button
              onClick={() => {
                window.history.replaceState(null, "", "/");
                setRestoring(false);
              }}
            >
              {machineName("local")}
            </Button>
          </>
        )}
      </main>
    );

  return (
    <MachineSelectionContext
      value={{
        owner,
        activeId,
        sessions,
        savedHosts,
        hosts,
        machineName,
        LocalIcon: localHardware?.laptop ? Laptop : Monitor,
        hostsError: savedHostsQuery.error?.message ?? null,
        canSwitch,
        machines: [...workspaces].map(([id, machine]) => ({
          id,
          workspace: machine.workspace,
          session: sessions.find((session) => session.id === id) ?? null,
        })),
        hiddenMachines,
        isMachineVisible: (key) => !hiddenMachines.has(key),
        setMachineVisible,
        showAllMachines,
        settingsMachine,
        setSettingsMachine,
        openMachineSettings,
        selectLocal: () => setActiveId("local"),
        connectBackground,
        open,
      }}
    >
      {canSwitch && <UpdateHandoff workspace={owner} />}
      {canSwitch && "__ORX_DESKTOP__" in window && <ServerStopped workspace={owner} />}
      {[...workspaces].map(([id, machine]) => (
        <WorkspaceView
          key={machine.workspace.identity}
          machine={machine}
          active={id === activeId}
          streaming={!placeholder && (id === "local" ? localReachable : usable(sessions.find((session) => session.id === id)?.status ?? "disconnected"))}
          replace={
            id === "local"
              ? replaceLocal
              : () =>
                  setWorkspaces((current) =>
                    new Map(current).set(id, createMachine(owner.queryClient, id)),
                  )
          }
        />
      ))}
    </MachineSelectionContext>
  );
}

export function Machines() {
  const [local, setLocal] = useState(() =>
    createMachine(
      createQueryClient(),
      "local",
      new URL(location.href).searchParams.has("machine")
        ? "/"
        : browserLocation(),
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
