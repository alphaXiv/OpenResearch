import { routePath } from "@/api/apiPath";
import { useMachines } from "@/hooks/useMachines";
import { WorkspaceDomContext } from "@/components/ui/WorkspaceDom";
import { useWorkspace } from "@/hooks/useWorkspace";
import { AlphaXivNotConnectedError, OpenResearchAccountError } from "@/api/api";
import { Menu } from "@base-ui/react/menu";
import { useContext, useEffect, useRef, useState } from "react";
import { UserRound } from "lucide-react";
import type { DialogContentProps } from "@/components/ui/dialogs";
import { m } from "@/paraglide/messages.js";
import { confirmOpenResearchSignOut } from "@/utils/confirmOpenResearchSignOut";
import { mutSignOutOpenResearch } from "@/queries/settings";
import { accountErrorMessage, OpenResearchAccount } from "@/components/settings/OpenResearchAccount";
import { useOwnName, YouAvatar } from "@/components/swarm/YouMark";

import { Button, DialogContent, DialogTitle, MenuItem, Spinner } from "@/components/ui";

/**
 * A browser on another machine than the server opens alphaXiv itself, in a tab
 * reserved during the click so the pop-up blocker allows it.
 */
function reserveTab(): Window | null {
  if ("__ORX_DESKTOP__" in window || ["127.0.0.1", "localhost", "[::1]"].includes(location.hostname)) return null;
  return window.open("/remote-launch", "_blank");
}

export function useSignIn() {
  const workspace = useWorkspace();
  const { owner } = useMachines();
  const { queryClient, workspaceKey } = owner;
  const { invalidateFamilies } = owner.invalidation;
  const { showCustomDialog } = workspace.dialogs;
  function refreshAccount() {
    invalidateFamilies(["getOpenResearchAccount", "getOpenResearchSettings", "getComputeSettings", "getProjectLink"]);
    void queryClient.invalidateQueries({ queryKey: workspaceKey("alphaXivFolders") });
    void queryClient.invalidateQueries({ queryKey: workspaceKey("alphaXivPapers") });
    void queryClient.invalidateQueries({ queryKey: workspaceKey("alphaXivMe") });
  }

  return (connectOnly: boolean, returnFocus: HTMLElement | null, onSignedIn?: () => void) => {
    const tab = { current: reserveTab() };
    showCustomDialog({
      component: SignInDialog,
      props: { connectOnly, returnFocus, tab },
      onCancel: () => {
        tab.current?.close();
        refreshAccount();
      },
      onConfirm: () => {
        window.ipc?.postMessage("window:focus");
        refreshAccount();
        onSignedIn?.();
      },
    });
  };
}

export function AccountChip({ onDetails }: { onDetails: () => void }) {
  const workspace = useWorkspace();
  const { owner } = useMachines();
  const { useOpenResearchAccount, useAlphaXivFolders, useAlphaXivMe } = owner.queries;
  const openSignIn = useSignIn();
  const { portalContainer } = useContext(WorkspaceDomContext);
  const accountQuery = useOpenResearchAccount();
  const user = accountQuery.data?.user;
  const alphaXivNotConnected = useAlphaXivFolders().error instanceof AlphaXivNotConnectedError;
  const chipRef = useRef<HTMLButtonElement>(null);
  const focusAfterLogin = useRef(false);
  const name = useOwnName() || user?.email || "";
  const profilePending = useAlphaXivMe().isPending;

  const signIn = (connectOnly: boolean) => openSignIn(connectOnly, chipRef.current, () => { focusAfterLogin.current = true; });

  useEffect(() => {
    if (user && focusAfterLogin.current) { chipRef.current?.focus(); focusAfterLogin.current = false; }
  }, [user]);

  const reason = accountErrorMessage(accountQuery.error);
  const stateLabel = accountQuery.error instanceof OpenResearchAccountError && accountQuery.error.kind === "offline" ? m.account_offline_label() : m.account_error_label();
  const signedOutLabel = reason ? stateLabel : accountQuery.isLoading ? m.common_checking() : m.settings_sign_in();
  const label = !user ? signedOutLabel : profilePending ? m.common_checking() : name;
  const chipClass = "flex h-9 min-w-0 flex-1 items-center gap-2 rounded-md ps-1.5 pe-2 text-start hover:bg-surface data-popup-open:bg-surface focus-visible:outline-2 focus-visible:outline-focus";
  const markClass = "flex size-5 shrink-0 items-center justify-center rounded-full bg-panel text-2xs font-medium text-text";
  const initial = <span className={markClass} aria-hidden="true">{name.trim().charAt(0).toLocaleUpperCase()}</span>;
  const contents = <>
    {user && !profilePending ? <YouAvatar size={20} fallback={initial} /> : <span className={markClass} aria-hidden="true"><UserRound size={13} /></span>}
    <span dir="auto" className="truncate text-sm text-text">{label}</span>
  </>;

  return user || reason ? <Menu.Root modal={false} loopFocus>
      <Menu.Trigger ref={chipRef} aria-label={`${label}${user && reason ? ` · ${stateLabel}` : ""} · ${m.account_menu()}`} className={chipClass}>{contents}</Menu.Trigger>
      <Menu.Portal container={portalContainer}><Menu.Positioner side="top" align="start" sideOffset={6} collisionPadding={8} className="z-50">
        <Menu.Popup aria-label={m.account_menu()} className="outline-none max-h-(--available-height) overflow-y-auto w-64 max-w-[calc(100vw-1rem)] rounded-lg border border-border bg-background p-1.5 shadow-menu">
          <div className="flex flex-col gap-1 border-b border-border-variant px-2 py-2 text-sm break-words">{user && <OpenResearchAccount user={user} />}{user && <span className="text-xs text-subtext">{user.alphaxivUrl ? "alphaXiv" : "OpenResearch"}</span>}{reason && <span role="status">{reason}</span>}</div>
          {reason && <Menu.Item nativeButton render={<MenuItem className="data-highlighted:bg-surface" />} onClick={() => void accountQuery.refetch()}>{m.settings_check_again()}</Menu.Item>}
          {user && !accountQuery.isError && alphaXivNotConnected && <Menu.Item nativeButton render={<MenuItem className="data-highlighted:bg-surface" />} onClick={() => signIn(true)}>{m.library_connect()}</Menu.Item>}
          <Menu.Item nativeButton render={<MenuItem className="data-highlighted:bg-surface" />} onClick={onDetails}>{m.account_details()}</Menu.Item>
          {user && <Menu.Item nativeButton render={<MenuItem className="data-highlighted:bg-surface" />} onClick={() => confirmOpenResearchSignOut(workspace.dialogs, () => mutSignOutOpenResearch.runAsHeadlessPromise(owner, {}))}>{m.settings_openresearch_sign_out()}</Menu.Item>}
        </Menu.Popup>
      </Menu.Positioner></Menu.Portal>
    </Menu.Root> : <button ref={chipRef} type="button" className={chipClass} disabled={accountQuery.isLoading} onClick={() => signIn(false)}>{contents}</button>;
}

const TRY_AGAIN_LATER = 75;

interface Failure {
  exitCode?: number;
  error?: string;
}

function SignInDialog({ connectOnly, returnFocus, tab, confirm, cancel }: DialogContentProps<void> & {
  connectOnly: boolean;
  returnFocus: HTMLElement | null;
  tab: { current: Window | null };
}) {
  const [attempt, setAttempt] = useState(0);
  const [error, setError] = useState<string | null>(null);
  const cancelRef = useRef<HTMLButtonElement>(null);

  const fail = ({ exitCode, error }: Failure) => {
    tab.current?.close();
    tab.current = null;
    if (connectOnly) setError(error ?? m.account_alphaxiv_not_connected());
    else setError(exitCode === TRY_AGAIN_LATER ? m.account_alphaxiv_unavailable() : m.account_sign_in_failed());
  };

  const retry = () => {
    tab.current = reserveTab();
    setError(null);
    setAttempt((value) => value + 1);
  };

  return <DialogContent initialFocus={cancelRef} finalFocus={() => returnFocus} className="w-140 max-h-[calc(100vh_-_40px)] overflow-y-auto p-5 text-text">
    <DialogTitle className="mb-4">{connectOnly ? m.library_connect() : m.account_sign_in_alphaxiv()}</DialogTitle>
    {error
      ? <p role="alert" className="mt-0 mb-3 text-sm text-accent-red">{error}</p>
      : <LoginSession key={attempt} connectOnly={connectOnly} tab={tab.current} onComplete={() => confirm()} onError={fail} />}
    <div className="mt-4 flex justify-end gap-2">
      {error && <Button onClick={retry}>{m.app_retry()}</Button>}
      <Button ref={cancelRef} onClick={cancel}>{m.settings_page_cancel()}</Button>
    </div>
  </DialogContent>;
}

interface Prompt {
  url: string;
  code?: string;
}

export function LoginSession({
  connectOnly,
  tab,
  onComplete,
  onError,
}: {
  connectOnly: boolean;
  tab: Window | null;
  onComplete: () => void;
  onError: (failure: Failure) => void;
}) {
  const { socketUrl } = useMachines().owner;
  const [prompt, setPrompt] = useState<Prompt | null>(null);
  const callbacks = useRef({ onComplete, onError });
  callbacks.current = { onComplete, onError };
  useEffect(() => {
    let socket: WebSocket | undefined;
    let output = "";
    let opened = false;
    let finished = false;
    const open = (url: string) => {
      if (opened) return;
      opened = true;
      if (tab && !tab.closed) tab.location.replace(url);
      else window.open(url, "_blank");
    };
    const show = (next: Prompt) => {
      setPrompt(next);
      if (next.code) open(next.url);
      else tab?.close();
    };
    let disposed = false;
    let terminal: import("@xterm/xterm").Terminal | undefined;
    const timer = window.setTimeout(() => {
      void import("@xterm/xterm")
        .then(({ Terminal: Xterm }) => {
          if (disposed) return;
          // ConPTY holds `orx login`'s output until a terminal answers its queries.
          terminal = new Xterm();
          terminal.onData((data) => {
            if (socket?.readyState === WebSocket.OPEN) socket.send(new TextEncoder().encode(data));
          });
          socket = new WebSocket(socketUrl(routePath(connectOnly ? "settings.alphaxiv.login" : "settings.openresearch.login", null)));
          socket.binaryType = "arraybuffer";
          // ConPTY hard-wraps at the terminal's width, which would split the sign-in URL.
          socket.onopen = () => socket?.send(JSON.stringify({ type: "resize", cols: 1000, rows: 24 }));
          socket.onmessage = (event: MessageEvent<unknown>) => {
            if (event.data instanceof ArrayBuffer) {
              terminal?.write(new Uint8Array(event.data));
              output += new TextDecoder().decode(event.data);
              const url = /https?:\/\/\S+(?=\s)/.exec(output.replaceAll("\u001b", " "))?.[0];
              if (url) show({ url, code: /approve the code (\S+):/.exec(output)?.[1] });
              return;
            }
            if (typeof event.data !== "string") return;
            let value: unknown;
            try { value = JSON.parse(event.data); } catch { return; }
            if (typeof value !== "object" || value === null || !("type" in value)) return;
            if (value.type === "authUrl" && "url" in value && typeof value.url === "string" && /^https?:\/\//.test(value.url)) {
              show({ url: value.url, code: "code" in value && typeof value.code === "string" ? value.code : undefined });
            } else if (value.type === "complete") {
              finished = true;
              callbacks.current.onComplete();
            } else if (value.type === "error") {
              finished = true;
              callbacks.current.onError({
                exitCode: "exitCode" in value && typeof value.exitCode === "number" ? value.exitCode : undefined,
                error: "error" in value && typeof value.error === "string" ? value.error : undefined,
              });
            }
          };
          socket.onclose = () => { if (!finished) callbacks.current.onError({}); };
        })
        .catch(() => {
          if (!disposed && !finished) callbacks.current.onError({});
        });
    }, 0);
    return () => { disposed = true; clearTimeout(timer); terminal?.dispose(); if (socket) { socket.onclose = null; socket.close(); } };
  }, [connectOnly, tab, socketUrl]);

  if (prompt?.code) {
    return <>
      <div role="status" className="mb-3 flex items-center gap-2 text-sm text-subtext"><Spinner />{m.account_waiting_approval()}</div>
      <p className="m-0 text-sm text-subtext">{m.account_approve_code()}</p>
      <p dir="ltr" className="my-3 font-mono text-2xl font-medium tracking-widest text-text">{prompt.code}</p>
      <a href={prompt.url} target="_blank" rel="noreferrer" className="text-sm text-text underline">{m.account_open_alphaxiv()}</a>
    </>;
  }
  return <>
    <div role="status" className="mb-3 flex items-center gap-2 text-sm text-subtext"><Spinner />{m.account_finish_browser()}</div>
    {prompt && <a href={prompt.url} target="_blank" rel="noreferrer" className="break-all text-sm text-text underline">{prompt.url}</a>}
  </>;
}
