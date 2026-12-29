import { useContext, useState } from "react";
import { WorkspaceDomContext } from "@/components/ui/WorkspaceDom";
import { useWorkspace } from "@/hooks/useWorkspace";
import { useQuery } from "@tanstack/react-query";
import { useMutate } from "@clo/react-mutation";
import { mutSetGithubForNewProjects } from "@/mutations/settings";
import { mutDeleteOverleafSession, mutDeleteOverleafToken, mutSaveOverleafSession, mutSaveOverleafToken } from "@/mutations/overleaf";
import { ChevronDown, ExternalLink } from "lucide-react";
import type { Project } from "@/api/api";
import { m } from "@/paraglide/messages.js";
import { TokenForm } from "./GitTokenForm";
import { Popover } from "@base-ui/react/popover";
import { DirectionProvider } from "@base-ui/react/direction-provider";
import { Badge, Button, ButtonLink, MenuItem, Switch } from "@/components/ui";
import { SETTINGS_CARD_CLASS_NAME, KV_CLASS_NAME } from "./settingsClassNames";
import { useProjectGithubSync } from "@/hooks/useProjectGithubSync";
import { useCommandRun } from "@/hooks/useCommandRun";
import { RunnableNote, CommandRunTerminal } from "./RunnableNote";

export function GithubSettings({ remote }: { remote: boolean }) {
  const workspace = useWorkspace();
  const {
    getProjectDefaultsQuery,
    githubAccountQuery,
    githubOrganizationsQuery,
  } = workspace.queries;
  const { queryClient } = workspace;

  const settingsQuery = useQuery(getProjectDefaultsQuery());
  const settings = settingsQuery.data ?? null;
  useQuery({ ...githubAccountQuery(), enabled: Boolean(settings?.githubAuthenticated) });
  useQuery({ ...githubOrganizationsQuery(), enabled: Boolean(settings?.githubAuthenticated) });
  const save = useMutate(mutSetGithubForNewProjects);
  const failure: unknown = save.error ?? settingsQuery.error;
  const failureText = failure instanceof Error ? failure.message : String(failure);
  const error = failure ? failureText : null;

  const load = async () => {
    await settingsQuery.refetch({ cancelRefetch: false });
    await Promise.all([
      queryClient.invalidateQueries(githubAccountQuery()),
      queryClient.invalidateQueries(githubOrganizationsQuery()),
    ]);
  };
  const gh = useCommandRun();

  return (
    <>
      <h2>{m.settings_page_git_hub_publishing()}</h2>
      {!settings ? (
        error ? <div className="error">{error}</div> : (
          <div className={`${SETTINGS_CARD_CLASS_NAME} mt-3`} role="status" aria-label={m.settings_page_loading()} aria-busy="true">
            <div aria-hidden="true" className="motion-safe:animate-pulse">
              <div className="mb-4 flex justify-start"><div className="h-6 w-48 rounded-full bg-surface" /></div>
              <div className="flex items-center justify-between gap-6">
                <div className="flex-1 space-y-2">
                  <div className="h-5 w-2/3 rounded-xs bg-surface" />
                  <div className="h-4 rounded-xs bg-surface" />
                  <div className="h-4 w-3/4 rounded-xs bg-surface" />
                </div>
                <div className="h-6 w-10 shrink-0 rounded-full bg-surface" />
              </div>
              <div className="mt-6 h-4 w-44 rounded-xs bg-surface" />
              <div className="mt-2 h-8 rounded-xs bg-surface" />
            </div>
          </div>
        )
      ) : (
        <div className={`${SETTINGS_CARD_CLASS_NAME} mt-3`}>
          <div className="mb-4 flex justify-start">
            <Badge variant={settings.githubAuthenticated ? "success" : settings.ghInstalled ? "warning" : "error"}>
              {settings.githubAuthenticated ? m.settings_connected_via_github_cli() : m.settings_not_connected()}
            </Badge>
          </div>
          <div className="flex items-center justify-between gap-6 [&_p]:mt-1 [&_p]:mb-0 [&_p]:text-sm [&_p]:leading-relaxed">
            <div>
              <div className="project-default-title text-base font-medium">{m.settings_page_enable_git_hub_syncing_for_new_projects()}</div>
              <p>
                {m.settings_page_when_enabled_each_new_project_gets_a_private()}
              </p>
            </div>
            <Switch
              type="button"
              checked={settings.githubForNewProjects}
              aria-label={m.settings_page_enable_git_hub_syncing_for_new_projects()}
              disabled={!settings.githubAuthenticated && !settings.githubForNewProjects}
              onClick={() => save.run(workspace, !settings.githubForNewProjects)}
            />
          </div>
          {!settings.githubAuthenticated && (
            <div className="mt-4">
              <GitHubCliHelp ghInstalled={settings.ghInstalled} remote={remote} onCheck={load} onRun={gh.start} />
            </div>
          )}
          <CommandRunTerminal run={gh.run} onComplete={() => void load()} onClose={gh.clear} />
          {error && <div className="error">{error}</div>}
        </div>
      )}
    </>
  );
}

function GitHubCliHelp({
  ghInstalled,
  remote,
  onCheck,
  onRun,
}: {
  ghInstalled: boolean;
  remote: boolean;
  onCheck: () => Promise<void>;
  onRun: (command: string, path: string) => void;
}) {
  const [checking, setChecking] = useState(false);
  const check = () => {
    setChecking(true);
    void onCheck().finally(() => setChecking(false));
  };

  return (
    <>
      <RunnableNote
        note={ghInstalled ? m.settings_run_gh_auth_login() : m.settings_install_gh_then_login()}
        className="git-card-helper m-0 text-sm leading-relaxed text-text"
        disabled={remote || !ghInstalled}
        onRun={onRun}
      />
      <div className="flex flex-wrap gap-2 mt-2.5">
        {!ghInstalled && (
          <ButtonLink variant="primary"
            href="https://cli.github.com/"
            target="_blank"
            rel="noreferrer"
          >
            {m.settings_page_install_git_hub_cli()} <ExternalLink size={12} />
          </ButtonLink>
        )}
        <Button type="button" variant={ghInstalled ? "warning" : "default"} disabled={checking} onClick={check}>
          {checking ? m.common_checking() : m.settings_check_again()}
        </Button>
      </div>
    </>
  );
}

export function OverleafCard() {
  const workspace = useWorkspace();
  const settings = useQuery(workspace.queries.getOverleafSettingsQuery());
  const [tokenOpen, setTokenOpen] = useState(false);
  const [sessionOpen, setSessionOpen] = useState(false);

  return (
    <>
      <h2>{m.settings_page_overleaf()}</h2>
      <p className="mt-1 mb-3 text-sm text-text">{m.settings_overleaf_intro()}</p>
      <div className={`${SETTINGS_CARD_CLASS_NAME} space-y-5`}>
        <div>
          <div className="flex items-center justify-between gap-4">
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-base font-medium">{m.settings_overleaf_file_sync()}</span>
              <Badge variant={settings.data?.hasToken ? "success" : "default"}>
                {settings.isPending ? m.common_checking() : !settings.data ? m.model_picker_unavailable() : settings.data.hasToken ? m.settings_saved() : m.settings_not_set()}
              </Badge>
            </div>
            {settings.data?.hasToken ? (
              <Button size="small" onClick={() => mutDeleteOverleafToken.run(workspace)}>
                {m.remote_disconnect()}
              </Button>
            ) : (
              <Button size="small" disabled={!settings.data} aria-expanded={tokenOpen} onClick={() => setTokenOpen(!tokenOpen)}>
                {tokenOpen ? m.tour_close() : m.settings_connect()}
              </Button>
            )}
          </div>
          {tokenOpen && !settings.data?.hasToken && (
            <div className="mt-3">
              <p className="mt-0 mb-2 text-sm leading-relaxed text-text">{m.overleaf_token_instructions()}</p>
              <TokenForm
                save={(token) => mutSaveOverleafToken.runAsHeadlessPromise(workspace, token, {})}
                onSaved={() => setTokenOpen(false)}
                placeholder={m.settings_page_overleaf_git_authentication_token()}
                createHref="https://www.overleaf.com/user/settings"
              />
            </div>
          )}
        </div>
        <div>
          <div className="flex items-center justify-between gap-4">
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-base font-medium">{m.settings_overleaf_live_sync()}</span>
              <Badge variant={settings.data?.hasSession ? "success" : "default"}>
                {settings.isPending ? m.common_checking() : !settings.data ? m.model_picker_unavailable() : settings.data.hasSession ? m.settings_saved() : m.settings_not_set()}
              </Badge>
            </div>
            {settings.data?.hasSession ? (
              <Button size="small" onClick={() => mutDeleteOverleafSession.run(workspace)}>
                {m.remote_disconnect()}
              </Button>
            ) : (
              <Button size="small" disabled={!settings.data} aria-expanded={sessionOpen} onClick={() => setSessionOpen(!sessionOpen)}>
                {sessionOpen ? m.tour_close() : m.settings_connect()}
              </Button>
            )}
          </div>
          {sessionOpen && !settings.data?.hasSession && (
            <div className="mt-3">
              <p className="mt-0 mb-2 text-sm leading-relaxed text-text">{m.overleaf_session_instructions()}</p>
              <TokenForm
                save={(session) => mutSaveOverleafSession.runAsHeadlessPromise(workspace, session, null, {})}
                onSaved={() => setSessionOpen(false)}
                placeholder={m.overleaf_session_cookie()}
                createHref="https://www.overleaf.com/project"
                createLabel={m.overleaf_open_overleaf()}
              />
            </div>
          )}
        </div>
        {settings.error && <div className="error">{settings.error.message}</div>}
      </div>
    </>
  );
}

export function GitTab({ project }: { project: Project }) {
  const { portalContainer } = useContext(WorkspaceDomContext);

  const [ownerMenuOpen, setOwnerMenuOpen] = useState(false);
  const { status, error, saving, hasRepository, access, owners, initialize, enable, disable } = useProjectGithubSync(project.id, ownerMenuOpen);

  const enableSync = (owner?: string) => {
    setOwnerMenuOpen(false);
    enable(owner);
  };

  return (
    <>
      {error && !status ? (
        <div className="error">{error}</div>
      ) : !status ? (
        <div className="mt-4 min-h-22" role="status" aria-label={m.settings_page_loading()} aria-busy="true">
          <div aria-hidden="true" className="motion-safe:animate-pulse">
            <div className="flex items-center gap-4">
              <div className="h-4 w-16 rounded-xs bg-surface" />
              <div className="h-6 w-24 rounded-full bg-surface" />
            </div>
            <div className="mt-3.5 h-8 w-48 rounded-xs bg-surface" />
          </div>
        </div>
      ) : (
        <>
          <div className="mt-4 min-h-22">
            {!status.initialized && <div className="flex flex-wrap gap-2 mt-3.5"><Button variant="primary" onClick={initialize}>{m.settings_page_initialize_git()}</Button></div>}
            <div className={KV_CLASS_NAME}>
              <span className="k">{m.settings_page_project()}</span><span className="v">{hasRepository ? <><span>{status.github.owner}/{status.github.repo}</span>{!status.github.enabled && <Badge>{m.settings_page_syncing_off()}</Badge>}</> : <Badge>{m.settings_page_local_only()}</Badge>}</span>
              {status.github.enabled && <><span className="k">{m.settings_page_sync()}</span><span className="v">{status.github.syncStatus}</span></>}
            </div>
            {status.github.authenticated && !status.github.enabled && (
              <div className="flex flex-wrap gap-2 mt-3.5">
                {hasRepository && status.github.url && <ButtonLink href={status.github.url} target="_blank" rel="noreferrer">{m.settings_page_open_on_git_hub()} <ExternalLink size={12} /></ButtonLink>}
                <DirectionProvider direction={typeof document !== "undefined" && document.documentElement.dir === "rtl" ? "rtl" : "ltr"}>
                  <Popover.Root open={ownerMenuOpen} onOpenChange={setOwnerMenuOpen}>
                    <div className="relative">
                      {access.canResume ? (
                        <Button variant="primary" disabled={saving || access.checking || Boolean(access.error)} onClick={() => enableSync()}>{saving ? m.repository_enabling() : access.checking ? m.common_checking() : m.repository_enable_syncing()}</Button>
                      ) : (
                        <Popover.Trigger render={<Button variant="primary" />} disabled={saving || access.checking || Boolean(access.error)}>{saving ? m.repository_enabling() : access.checking ? m.common_checking() : m.repository_enable_syncing()} {!access.checking && <ChevronDown size={14} />}</Popover.Trigger>
                      )}
                      <Popover.Portal container={portalContainer}>
                        <Popover.Positioner positionMethod="fixed" side="bottom" align="start" sideOffset={8} collisionPadding={16} className="z-50">
                          <Popover.Popup aria-label={m.settings_github_new_repository_destination()} className="outline-none w-72 max-w-[calc(100vw-2rem)] max-h-64 overflow-y-auto rounded-lg border border-border bg-background p-2 shadow-modal">
                            <div className="px-2 py-1 text-sm font-medium text-subtext">{m.settings_github_enable_under()}</div>
                            {hasRepository && <p className="px-2 py-1 m-0 text-sm text-text">{m.settings_create_private_github_repository()}</p>}
                            {owners.names.map((owner) => <MenuItem key={owner} onClick={() => enableSync(owner)}>{owner}</MenuItem>)}
                            {!owners.names.length && owners.loading && (
                              <div role="status" aria-label={m.settings_page_loading()} aria-busy="true" className="px-2 py-2">
                                <div aria-hidden="true" className="space-y-3 motion-safe:animate-pulse">
                                  <div className="h-4 w-28 rounded-xs bg-surface" />
                                  <div className="h-4 w-36 rounded-xs bg-surface" />
                                </div>
                              </div>
                            )}
                            {owners.error && (
                              <div className="px-2 py-1 text-sm text-text">
                                <p className="m-0">{owners.error}</p>
                                <Button size="small" className="mt-2" onClick={owners.retry}>{m.app_retry()}</Button>
                              </div>
                            )}
                          </Popover.Popup>
                        </Popover.Positioner>
                      </Popover.Portal>
                    </div>
                  </Popover.Root>
                </DirectionProvider>
                {access.error && (
                  <div className="basis-full text-sm text-text">
                    <p className="mt-2 mb-0">{access.error.message}</p>
                    <Button size="small" className="mt-2" onClick={access.retry}>{m.app_retry()}</Button>
                  </div>
                )}
              </div>
            )}
            {status.github.enabled && (
              <>
                <p className="git-card-helper mt-3.5 mx-0 mb-0 text-sm leading-relaxed text-text">
                  {m.settings_page_disabling_syncing_stops_automatic_pushes_compute_continues_to()}
                </p>
                <div className="flex flex-wrap gap-2 mt-3.5">
                  {status.github.url && <ButtonLink href={status.github.url} target="_blank" rel="noreferrer">{m.settings_page_open_on_git_hub()} <ExternalLink size={12} /></ButtonLink>}
                  <Button disabled={saving} onClick={disable}>{saving ? m.repository_updating() : m.repository_disable_syncing()}</Button>
                </div>
              </>
            )}
          </div>
          {error && <div className="error">{error}</div>}
        </>
      )}
    </>
  );
}
