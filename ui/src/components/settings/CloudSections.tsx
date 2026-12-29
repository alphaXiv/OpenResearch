import { useMachines } from "@/hooks/useMachines";
import { useSignIn } from "@/components/sidebar/AccountChip";
import { confirmOpenResearchSignOut } from "@/utils/confirmOpenResearchSignOut";
import { useId, useState } from "react";
import { useWorkspace } from "@/hooks/useWorkspace";
import { accountErrorMessage, OpenResearchAccount } from "./OpenResearchAccount";
import { OpenResearchSshKey } from "./OpenResearchSshKey";
import { skipToken, useQuery } from "@tanstack/react-query";
import {
  mutSignOutOpenResearch,
  mutSaveVercelSetup,
  mutSaveTinkerKey,
  mutSaveModalToken,
  mutSaveHfNamespace,
  mutSaveHfToken,
} from "@/mutations/settings";
import { ExternalLink, Info, RefreshCw } from "lucide-react";
import { type ComputeTargetSummary, type HfSettings, AlphaXivNotConnectedError } from "@/api/api";
import type { TeamPlan } from "@/api/api.gen";
import { m } from "@/paraglide/messages.js";
import { ltr } from "@/utils/i18n";
import { OptionPicker } from "@/components/chat/ModelPicker";
import { useDebouncedValue } from "@/components/projects/NewProjectForm";
import { Badge, Button, ButtonLink, DialogActions, Input, LoadingRow, Spinner, Tooltip } from "@/components/ui";
import { COMPUTE_DIAGNOSTIC_CLASS_NAME, SETTINGS_NOTE_CLASS_NAME } from "./settingsClassNames";
import { useCommandRun } from "@/hooks/useCommandRun";
import { RunnableNote, CommandRunTerminal } from "./RunnableNote";

const COMPUTE_DETAILS_CLASS_NAME = [
  "grid grid-cols-[9rem_minmax(0,1fr)] items-center gap-x-5 gap-y-2.5 font-sans text-base text-text",
  "[&_.k]:font-medium [&_.k]:text-sm [&_.k]:text-text",
  "[&_.v]:min-w-0 [&_.v]:flex [&_.v]:items-center [&_.v]:flex-wrap [&_.v]:gap-2",
  "[&_.v]:font-sans [&_.v]:text-base [&_.v]:text-text [&_.v]:break-words",
].join(" ");

export function ModalSection() {
  const workspace = useWorkspace();
  const { getModalSettingsQuery } = workspace.queries;
  const { queryClient } = workspace;
  const formId = useId();

  const sQuery = useQuery(getModalSettingsQuery());
  const s = sQuery.data ?? null;
  const [actionError, setError] = useState<string | null>(null);
  const error = actionError ?? sQuery.error?.message ?? null;
  const [tokenId, setTokenId] = useState("");
  const [tokenSecret, setTokenSecret] = useState("");
  const [refreshing, setRefreshing] = useState(false);
  const loading = sQuery.isPending || refreshing;
  const [saving, setSaving] = useState(false);

  async function refresh() {
    if (loading || saving) return;
    setRefreshing(true);
    setError(null);
    try {
      await queryClient.query({ ...getModalSettingsQuery(), staleTime: 0 });
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setRefreshing(false);
    }
  }

  async function submit(event: React.SubmitEvent) {
    event.preventDefault();
    if (!tokenId.trim() || !tokenSecret.trim() || loading || saving || s?.processEnv) return;
    setSaving(true);
    setError(null);
    try {
      await mutSaveModalToken.runAsHeadlessPromise(workspace, tokenId.trim(), tokenSecret.trim(), {});
      setTokenId("");
      setTokenSecret("");
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  }

  return (
    <>
      {!s && loading ? (
        <LoadingRow>
          <Spinner /> {m.settings_page_checking_modal()}
        </LoadingRow>
      ) : s && (
        <dl className="m-0 flex items-center justify-between gap-4 text-sm">
          <dt className="font-medium text-subtext">{m.settings_page_status()}</dt>
          <dd className="m-0">
            <Badge variant={s.tokenConfigured ? "success" : "warning"}>
              {s.tokenConfigured ? m.settings_page_ready_to_use() : m.settings_page_not_configured()}
            </Badge>
          </dd>
        </dl>
      )}
      {s?.processEnv && <p className="mt-2 mb-0 text-sm text-subtext">{m.settings_modal_env_override()}</p>}
      <form id={formId} className="mt-5 flex flex-col gap-4" onSubmit={(e) => void submit(e)}>
        <label className="flex flex-col gap-2 text-sm font-medium text-subtext">
          {s?.tokenConfigured ? m.settings_modal_replace_id() : m.settings_modal_token_id()}
          <Input type="password" value={tokenId} onChange={(event) => setTokenId(event.target.value)}
            placeholder={s?.maskedTokenId ?? "ak-…"} autoComplete="new-password" disabled={s?.processEnv} />
        </label>
        <label className="flex flex-col gap-2 text-sm font-medium text-subtext">
          {s?.tokenConfigured ? m.settings_modal_replace_secret() : m.settings_modal_token_secret()}
          <Input type="password" value={tokenSecret} onChange={(event) => setTokenSecret(event.target.value)}
            placeholder={s?.maskedTokenSecret ?? "as-…"} autoComplete="new-password" disabled={s?.processEnv} />
        </label>
        <a className="self-start text-sm text-subtext underline" href="https://modal.com/docs/sdk/py/latest/config" target="_blank" rel="noreferrer">
          {m.settings_modal_setup_help()}
        </a>
        {error && <p className="m-0 text-sm text-accent-red">{error}</p>}
        <DialogActions className="flex justify-end gap-2">
          <Button type="button" disabled={loading || saving} onClick={() => void refresh()}>
            <RefreshCw size={14} /> {m.settings_page_refresh()}
          </Button>
          <Button variant="primary" type="submit" form={formId} disabled={!tokenId.trim() || !tokenSecret.trim() || loading || saving || s?.processEnv}>
            {saving ? m.common_saving() : m.common_save()}
          </Button>
        </DialogActions>
      </form>
    </>
  );
}

const VERCEL_NEW_PROJECT = "openresearch";

const VERCEL_PLAN_LIMITS: Record<TeamPlan, () => string> = {
  hobby: m.settings_vercel_plan_hobby,
  pro: m.settings_vercel_plan_pro,
  enterprise: m.settings_vercel_plan_enterprise,
};

export function VercelSection() {
  const workspace = useWorkspace();
  const { getVercelScopes } = workspace.api;
  const { getVercelSettingsQuery } = workspace.queries;
  const formId = useId();

  const sQuery = useQuery(getVercelSettingsQuery());
  const s = sQuery.data ?? null;
  const [token, setToken] = useState("");
  const [pickedTeam, setPickedTeam] = useState<string | null>(null);
  const [pickedProject, setPickedProject] = useState<string | null>(null);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const typedToken = useDebouncedValue(token.trim(), 400);

  const savedScopes = s?.scopes ?? null;
  const lookup = typedToken || (pickedTeam && pickedTeam !== savedScopes?.teamId)
    ? { token: typedToken || null, teamId: pickedTeam }
    : null;
  const lookupQuery = useQuery({
    queryKey: workspace.workspaceKey("vercelScopes", lookup?.token, lookup?.teamId),
    queryFn: lookup ? () => getVercelScopes(lookup.token, lookup.teamId) : skipToken,
    retry: false,
    gcTime: 0,
  });
  const scopes = lookup ? lookupQuery.data ?? null : savedScopes;
  const lookupError = lookup ? lookupQuery.error?.message ?? null : s?.error ?? null;
  const finding = lookup !== null && lookupQuery.isFetching;

  const teamId = pickedTeam ?? scopes?.teamId ?? null;
  const team = scopes?.teams.find((item) => item.id === teamId) ?? null;
  const projects = scopes?.teamId === teamId ? scopes.projects : [];
  const hasDefaultProject = projects.some((project) => project.name === VERCEL_NEW_PROJECT);
  const savedProject = teamId === savedScopes?.teamId && projects.some((project) => project.id === s?.projectId)
    ? s?.projectId ?? null
    : null;
  const projectId = pickedProject
    ?? savedProject
    ?? projects.find((project) => project.name === VERCEL_NEW_PROJECT)?.id
    ?? "new";
  const projectChoices = [
    ...(hasDefaultProject ? [] : [{ id: "new", label: m.settings_vercel_new_project({ name: VERCEL_NEW_PROJECT }) }]),
    ...projects.map((project) => ({ id: project.id, label: project.name })),
  ];

  const locked = !!s?.processEnv;
  const changed = !!typedToken || teamId !== savedScopes?.teamId || projectId !== s?.projectId;
  const canSave = !locked && !saving && !finding && changed && !!scopes && !!teamId && (!!typedToken || !!s?.maskedToken);

  async function submit(event: React.SubmitEvent) {
    event.preventDefault();
    if (!canSave || !teamId) return;
    setSaving(true);
    setSaveError(null);
    try {
      await mutSaveVercelSetup.runAsHeadlessPromise(workspace, {
        token: typedToken || null,
        teamId,
        projectId: projectId === "new" ? null : projectId,
        newProject: projectId === "new" ? VERCEL_NEW_PROJECT : null,
      }, {});
      setToken("");
      setPickedTeam(null);
      setPickedProject(null);
    } catch (err) {
      setSaveError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  }

  if (!s) {
    return sQuery.error
      ? <div className="error">{sQuery.error.message}</div>
      : <LoadingRow><Spinner /> {m.settings_page_checking_vercel()}</LoadingRow>;
  }

  return (
    <>
      <dl className="m-0 flex items-center justify-between gap-4 text-sm">
        <dt className="font-medium text-subtext">{m.settings_page_status()}</dt>
        <dd className="m-0">
          {!s.configured ? (
            <Badge variant="warning">{m.settings_page_not_configured()}</Badge>
          ) : s.error ? (
            <Badge variant="error">{m.settings_vercel_cant_connect()}</Badge>
          ) : (
            <Badge variant="success">{m.settings_page_ready()}</Badge>
          )}
        </dd>
      </dl>
      {locked && <p className={SETTINGS_NOTE_CLASS_NAME}>{m.settings_vercel_env_override()}</p>}
      {!locked && s.oidc && <p className={SETTINGS_NOTE_CLASS_NAME}>{m.settings_vercel_replaces_oidc()}</p>}
      <form id={formId} className="mt-5 flex flex-col gap-4" onSubmit={(e) => void submit(e)}>
        <label className="flex flex-col gap-2 text-sm font-medium text-subtext">
          {s.maskedToken ? m.settings_replace_token() : m.settings_vercel_access_token()}
          <Input
            type="password"
            value={token}
            onChange={(event) => {
              setToken(event.target.value);
              setPickedTeam(null);
              setPickedProject(null);
            }}
            placeholder={s.maskedToken ?? undefined}
            autoComplete="new-password"
            disabled={locked}
          />
        </label>
        <a className="self-start text-sm text-subtext underline" href="https://vercel.com/account/settings/tokens" target="_blank" rel="noreferrer">
          {m.settings_vercel_create_token()}
        </a>
        {finding && !scopes ? (
          <LoadingRow><Spinner /> {m.settings_vercel_finding_teams()}</LoadingRow>
        ) : lookupError ? (
          <p className="m-0 text-sm text-accent-red break-words">{lookupError}</p>
        ) : scopes && (
          <>
            <label className="flex flex-col gap-2 text-sm font-medium text-subtext">
              {m.settings_vercel_team()}
              <OptionPicker
                choices={scopes.teams.map((item) => ({ id: item.id, label: item.name }))}
                value={teamId}
                variant="field"
                floating
                dropDown
                disabled={locked || saving}
                onSelect={(id) => {
                  setPickedTeam(id);
                  setPickedProject(null);
                }}
              />
              {team?.plan && <span className="font-normal">{VERCEL_PLAN_LIMITS[team.plan]()}</span>}
            </label>
            <label className="flex flex-col gap-2 text-sm font-medium text-subtext">
              {m.settings_vercel_project()}
              <OptionPicker
                choices={projectChoices}
                value={projectId}
                variant="field"
                floating
                dropDown
                disabled={locked || saving || finding}
                onSelect={setPickedProject}
              />
            </label>
          </>
        )}
        {saveError && <p className="m-0 text-sm text-accent-red break-words">{saveError}</p>}
        <DialogActions className="flex justify-end gap-2">
          <Button variant="primary" type="submit" form={formId} disabled={!canSave}>
            {saving ? m.common_saving() : m.common_save()}
          </Button>
        </DialogActions>
      </form>
    </>
  );
}

export function OpenResearchSection({ remote }: { remote: boolean }) {
  const { getOpenResearchSettingsQuery } = useWorkspace().queries;

  const settingsQuery = useQuery(getOpenResearchSettingsQuery());
  const { owner } = useMachines();
  const { useOpenResearchAccount, useAlphaXivFolders } = owner.queries;
  const openSignIn = useSignIn();
  const accountQuery = useOpenResearchAccount();
  const account = remote ? undefined : accountQuery.data;
  const accountFailed = !remote && accountQuery.isError;
  const folders = useAlphaXivFolders();
  const alphaXivStatus = folders.isSuccess ? m.library_connected() : folders.error instanceof AlphaXivNotConnectedError ? m.library_not_connected() : null;
  const [editProfileBefore, editProfileAfter] = m.settings_openresearch_edit_profile({ settings: "\0" }).split("\0");
  const accountError = remote ? null : accountErrorMessage(accountQuery.error);
  const s = settingsQuery.data;
  const signedOut = account && !account.loggedIn;
  const expired = signedOut && s?.loggedIn;
  const loadError = settingsQuery.error?.message;
  const busy = settingsQuery.isFetching;
  const refresh = () => { void accountQuery.refetch(); return settingsQuery.refetch(); };
  const { dialogs } = useWorkspace();

  return (
    <>
      {loadError && !s ? (
        <div className="error">{loadError}</div>
      ) : (
        <>
          <div className={COMPUTE_DETAILS_CLASS_NAME}>
            <span className="k">{m.settings_page_status()}</span>
            <span className="v">
              {!s && busy ? (
                <Badge className="gap-1.5" role="status"><Spinner />{m.common_checking()}</Badge>
              ) : signedOut ? (
                <Badge variant="warning">{m.settings_page_not_signed_in()}</Badge>
              ) : loadError || s?.error || accountFailed ? (
                <Badge variant="warning">{m.settings_page_unable_to_verify()}</Badge>
              ) : !s ? null : !s.loggedIn ? (
                <Badge variant="warning">{m.settings_page_not_signed_in()}</Badge>
              ) : s.sshKeyStatus === "matched" ? (
                <Badge variant="success">{m.settings_page_ready()}</Badge>
              ) : s.sshKeyStatus === "unknown" ? (
                <Badge variant="warning">{m.settings_page_unable_to_verify()}</Badge>
              ) : (
                <Badge variant="warning">{m.settings_page_not_configured()}</Badge>
              )}
            </span>
            {s?.loggedIn && !signedOut && <>
              {!remote && !accountFailed && <>
              <span className="k self-start">{account?.user?.alphaxivUrl ? m.settings_openresearch_alphaxiv_account() : m.settings_page_account()}</span>
              <span className="v">
                {accountQuery.isLoading ? m.common_checking() : <><OpenResearchAccount user={account?.user ?? null} />{alphaXivStatus && <span className="basis-full text-sm text-subtext">{alphaXivStatus}</span>}{account?.user?.alphaxivUrl && <span className="basis-full text-sm text-subtext">{editProfileBefore}<a className="text-text underline" href={new URL("/settings", account.user.alphaxivUrl).href} target="_blank" rel="noreferrer">{m.settings_openresearch_alphaxiv_settings()}</a>{editProfileAfter}</span>}</>}
              </span>
              </>}
              <span className="k self-start">{m.settings_openresearch_organizations()}</span>
              <div className="v">
                {s.organizations == null ? "—" : s.organizations.length === 0 ? m.settings_openresearch_no_orgs() : <ul className="m-0 list-none p-0 space-y-2">
                  {s.organizations.map((org) => <li key={org.id} className="min-w-0">
                    <div dir="auto">{org.name}{account?.user?.id === org.createdBy && <span className="text-sm text-subtext"> · {m.settings_openresearch_owner()}</span>}</div>
                    {s.organizations && s.organizations.length > 1 && <code className="text-sm text-subtext break-all">{org.id}</code>}
                  </li>)}
                </ul>}
                {s.organizations && s.organizations.length > 0 && <p className="basis-full m-0 text-sm text-subtext">{s.organizations.length === 1 ? m.settings_openresearch_one_org() : m.settings_openresearch_choose_org()}</p>}
              </div>
            </>}
            <span className="k">{m.settings_page_ssh_key()}</span>
            <span className="v">
              {!s?.loggedIn || signedOut ? "—" : s.sshKeyStatus === "matched" ? (
                <Badge variant="success">{m.settings_page_on_this_computer()}</Badge>
              ) : s.sshKeyStatus === "no_local_match" ? (
                <Badge variant="warning">{m.settings_page_not_on_this_computer()}</Badge>
              ) : s.sshKeyStatus === "none_registered" ? (
                <Badge variant="error">{m.settings_page_none_registered()}</Badge>
              ) : (
                <Badge>{m.settings_page_unknown()}</Badge>
              )}
            </span>
          </div>
          {remote && s && !s.loggedIn && (
            <p className="mt-4 mb-0 text-sm text-subtext">
              {m.settings_login_help({ command: ltr("orx login") })}
            </p>
          )}
          {!remote && !signedOut && s?.loggedIn && s.sshKeyToAdd && <OpenResearchSshKey sshKey={s.sshKeyToAdd} />}
          {remote && s?.loggedIn && s.sshKeyStatus === "none_registered" &&
            (s.sshKeyPath ? (
              <p dir="auto" className={SETTINGS_NOTE_CLASS_NAME}>
                {m.settings_page_add_one_with()} <code>orx ssh-key add {s.sshKeyPath}</code>.
              </p>
            ) : (
              <p dir="auto" className={SETTINGS_NOTE_CLASS_NAME}>
                {m.settings_page_no_key_on_this_computer_yet_create_one()}{" "}
                <code>ssh-keygen -t ed25519</code>{m.settings_page_then_add_it_with()}{" "}
                <code>orx ssh-key add</code>.
              </p>
            ))}
          {remote && s?.loggedIn && s.sshKeyStatus === "no_local_match" &&
            (s.sshKeyPath ? (
              <p dir="auto" className={SETTINGS_NOTE_CLASS_NAME}>
                {m.settings_register_computer_help({ register: ltr(`orx ssh-key add ${s.sshKeyPath}`), load: ltr("ssh-add") })}
              </p>
            ) : (
              <p dir="auto" className={SETTINGS_NOTE_CLASS_NAME}>
                {m.settings_page_no_key_on_this_computer_to_register_load()}{" "}
                <code>ssh-add</code>{m.settings_page_or_create_one_with()}{" "}
                <code>ssh-keygen -t ed25519</code>.
              </p>
            ))}
          {!busy && (expired || accountError || loadError || s?.error) && <p role="status" dir="auto" className="mt-4 mb-0 text-sm text-accent-red whitespace-pre-wrap break-words">{expired ? m.account_sign_in_expired() : accountError || loadError || s?.error}</p>}
        </>
      )}
      <DialogActions className="mt-4 flex flex-wrap justify-end gap-2">
        {(account?.apiUrl || s?.apiUrl) && <ButtonLink href={`${(account?.apiUrl || s?.apiUrl || "").replace(/\/$/, "")}/auth/login`} target="_blank" rel="noreferrer">{m.settings_openresearch_dashboard()} <ExternalLink size={14} /></ButtonLink>}
        {!remote && !signedOut && (account?.loggedIn || s?.loggedIn) && <Button disabled={busy} onClick={() => confirmOpenResearchSignOut(dialogs, () => mutSignOutOpenResearch.runAsHeadlessPromise(owner, {}))}>{m.settings_openresearch_sign_out()}</Button>}
        <Button onClick={() => void refresh()} disabled={busy}>
          <RefreshCw size={14} /> {busy ? m.common_checking() : m.settings_check_again()}
        </Button>
        {!remote && s && signedOut && (
          <Button variant="primary" disabled={busy} onClick={(event) => openSignIn(false, event.currentTarget)}>
            {m.account_sign_in_alphaxiv()}
          </Button>
        )}
      </DialogActions>
    </>
  );
}

export function TinkerSection({ target }: { target: ComputeTargetSummary }) {
  const formId = useId();
  const workspace = useWorkspace();
  const { getTinkerSettingsQuery } = workspace.queries;
  const { queryClient } = workspace;

  const [apiKey, setApiKey] = useState("");
  const [saving, setSaving] = useState(false);
  const [actionError, setError] = useState<string | null>(null);

  const settingsQuery = useQuery(getTinkerSettingsQuery());
  const settings = settingsQuery.data ?? null;
  const error = actionError ?? settingsQuery.error?.message ?? null;
  const [refreshing, setRefreshing] = useState(false);
  const checking = settingsQuery.isPending || refreshing;

  async function refresh() {
    if (checking || saving) return;
    setRefreshing(true);
    setError(null);
    try {
      await queryClient.query({ ...getTinkerSettingsQuery(), staleTime: 0 });
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setRefreshing(false);
    }
  }

  async function submit(e: React.SubmitEvent) {
    e.preventDefault();
    if (!apiKey.trim() || saving || checking) return;
    setSaving(true);
    setError(null);
    try {
      await mutSaveTinkerKey.runAsHeadlessPromise(workspace, apiKey.trim(), {});
      setApiKey("");
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  }

  return (
    <>
      {!settings && checking ? <LoadingRow><Spinner /> {m.common_checking()}</LoadingRow> : settings && <dl className="m-0 flex items-center justify-between gap-4 text-sm">
        <dt className="font-medium text-subtext">{m.settings_page_status()}</dt>
        <dd className="m-0">
          <Badge variant={settings.validationStatus === "valid" ? "success" : settings.validationStatus === "invalid" ? "error" : "warning"}>
            {settings.validationStatus === "valid" ? m.settings_page_ready()
              : settings.validationStatus === "invalid" ? m.settings_tinker_invalid_key()
                : settings.validationStatus === "billingRequired" ? m.settings_tinker_billing_required()
                  : m.settings_page_not_configured()}
          </Badge>
        </dd>
      </dl>}
      {settings?.validationStatus === "billingRequired" && (
        <p className="mt-2 mb-0 text-sm text-subtext">
          <a className="underline" href="https://tinker.thinkingmachines.ai/" target="_blank" rel="noreferrer">{m.settings_tinker_billing_help()}</a>
        </p>
      )}
      {settings?.processEnv && <p className="mt-2 mb-0 text-sm text-subtext">{m.settings_tinker_env_override()}</p>}
      <form id={formId} className="mt-5 flex flex-col gap-4" onSubmit={(e) => void submit(e)}>
        <label className="flex flex-col gap-2 text-sm font-medium text-subtext">
          {target.configured || (settings !== null && settings.validationStatus !== "missing") ? m.settings_replace_key() : m.onboarding_api_key()}
          <Input
            type="password"
            value={apiKey}
            placeholder={settings?.maskedKey ?? ""}
            onChange={(e) => setApiKey(e.target.value)}
            autoComplete="new-password"
          />
        </label>
        {error && <p className="m-0 text-sm text-accent-red">{error}</p>}
        <DialogActions className="flex justify-end gap-2">
          <Button type="button" disabled={saving || checking} onClick={() => void refresh()}>
            <RefreshCw size={14} /> {checking ? m.common_checking() : m.settings_check_again()}
          </Button>
          <Button variant="primary" type="submit" form={formId} disabled={!apiKey.trim() || saving || checking}>
            {saving ? m.settings_validating() : m.common_save()}
          </Button>
        </DialogActions>
      </form>
    </>
  );
}

function HfStatusBadge({ settings }: { settings: HfSettings }) {
  if (settings.validationStatus === "missing") return <Badge variant="warning">{m.settings_page_not_configured()}</Badge>;
  if (settings.validationStatus === "invalid") return <Badge variant="error">{m.settings_page_invalid_token()}</Badge>;
  if (settings.validationStatus !== "valid") return null;
  if (settings.jobsWrite === false)
    return (
      <span className="inline-flex items-center gap-2">
        <Badge variant="warning">{m.settings_page_no_job_write_permission()}</Badge>
        <Tooltip content={m.settings_hf_write_permission_help()} className="text-subtext">
          <Info size={16} />
        </Tooltip>
      </span>
    );
  if (settings.sourceStaging === false)
    return (
      <span className="inline-flex items-center gap-2">
        <Badge variant="warning">{m.settings_page_no_bucket_permission()}</Badge>
        <Tooltip content={m.settings_hf_bucket_permission_help()} className="text-subtext">
          <Info size={16} />
        </Tooltip>
      </span>
    );
  if (settings.jobsWrite === true && settings.sourceStaging === true)
    return <Badge variant="success">{m.settings_page_ready()}</Badge>;
  return null;
}

export function HfSection({ remote }: { remote: boolean }) {
  const formId = useId();
  const workspace = useWorkspace();
  const { getHfSettingsQuery } = workspace.queries;
  const { queryClient } = workspace;

  const settingsQuery = useQuery(getHfSettingsQuery());
  const settings = settingsQuery.data ?? null;
  const loadError = settings ? null : settingsQuery.error?.message ?? null;
  const [token, setToken] = useState("");
  const [saving, setSaving] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [namespaceSaving, setNamespaceSaving] = useState(false);
  const namespaceLabelId = useId();
  const login = useCommandRun();
  const busy = saving || refreshing || namespaceSaving;

  async function chooseNamespace(id: string) {
    if (!settings?.username || busy) return;
    setNamespaceSaving(true);
    setError(null);
    try {
      await mutSaveHfNamespace.runAsHeadlessPromise(workspace, id === settings.username ? null : id, {});
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setNamespaceSaving(false);
    }
  }

  async function refresh() {
    if (busy || (!settings && !loadError)) return;
    setRefreshing(true);
    setError(null);
    try {
      await queryClient.query({ ...getHfSettingsQuery(), staleTime: 0 });
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setRefreshing(false);
    }
  }

  async function submit(e: React.SubmitEvent) {
    e.preventDefault();
    if (!token.trim() || busy || (!settings && !loadError)) return;
    setSaving(true);
    setError(null);
    try {
      await mutSaveHfToken.runAsHeadlessPromise(workspace, token.trim(), {});
      setToken("");
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  }

  const personalNamespace = settings?.namespaceError && settings.namespaceSource === "syncedEnv" ? settings.username : null;

  return (
    <>
      {loadError ? (
        <div className="error">{loadError}</div>
      ) : !settings ? (
        <LoadingRow>
          <Spinner /> {m.settings_page_loading_status()}
        </LoadingRow>
      ) : (
        <>
          <dl className="m-0 flex flex-col gap-3 text-sm">
            {settings.username && <div className="flex items-center justify-between gap-4">
              <dt className="font-medium text-subtext">{m.settings_page_account()}</dt>
              <dd className="m-0 text-text">
                {settings.username}
              </dd>
            </div>}
            {settings.username && settings.orgs.length > 0 && !(settings.namespaceError && settings.namespaceSource === "env") && (
              <div className="flex items-center justify-between gap-4">
                <dt id={namespaceLabelId} className="font-medium text-subtext">{m.settings_hf_namespace()}</dt>
                <dd className="m-0 min-w-0">
                  <OptionPicker
                    choices={[
                      { id: settings.username, label: m.settings_hf_namespace_personal({ name: ltr(settings.username) }) },
                      ...settings.orgs.map((org) => ({
                        id: org.name,
                        label: org.plan
                          ? m.settings_hf_namespace_org_plan({ name: ltr(org.name), plan: ltr(org.plan) })
                          : org.name,
                      })),
                    ]}
                    value={settings.namespaceError ? null : (settings.namespace ?? settings.username)}
                    placeholder={m.settings_hf_namespace_choose()}
                    ariaLabelledBy={namespaceLabelId}
                    variant="field"
                    floating
                    dropDown
                    disabled={settings.namespaceSource === "env" || busy}
                    onSelect={(id) => void chooseNamespace(id)}
                  />
                </dd>
              </div>
            )}
            {(settings.validationStatus === "missing" || settings.validationStatus === "invalid" ||
              (settings.validationStatus === "valid" && (settings.jobsWrite !== null || settings.sourceStaging === false))) && (
                <div className="flex items-center justify-between gap-4">
                  <dt className="font-medium text-subtext">{m.settings_page_status()}</dt>
                  <dd className="m-0 text-text"><HfStatusBadge settings={settings} /></dd>
                </div>
              )}
          </dl>
          {settings.validationStatus === "unreachable" && settings.validationError && (
            <p className={COMPUTE_DIAGNOSTIC_CLASS_NAME}>{settings.validationError}</p>
          )}
          {settings.namespaceError && <p className={COMPUTE_DIAGNOSTIC_CLASS_NAME}>{settings.namespaceError}</p>}
          {personalNamespace && (
            <Button
              type="button"
              className="mt-2 self-start"
              disabled={busy}
              onClick={() => void chooseNamespace(personalNamespace)}
            >
              {m.settings_hf_namespace_use_personal({ name: ltr(personalNamespace) })}
            </Button>
          )}
          {settings.namespaceSource === "env" && (
            <p className={SETTINGS_NOTE_CLASS_NAME}>{m.settings_hf_namespace_env_override()}</p>
          )}
          {settings.sourceStaging === null && settings.sourceStagingError && (
            <p className={COMPUTE_DIAGNOSTIC_CLASS_NAME}>{settings.sourceStagingError}</p>
          )}
          {settings.source === "env" && (
            <p className={SETTINGS_NOTE_CLASS_NAME}>
              {m.settings_page_hf_token_is_set_in_the_environment_and()}
            </p>
          )}
          {settings.validationStatus === "valid" && settings.jobsWrite === null && !settings.namespaceError && (
            <RunnableNote
              note={m.settings_hf_token_help({ login: "`hf auth login`", url: ltr("huggingface.co/settings/tokens") })}
              className={SETTINGS_NOTE_CLASS_NAME}
              disabled={remote}
              onRun={login.start}
            />
          )}
          <CommandRunTerminal run={login.run} onComplete={() => void settingsQuery.refetch()} onClose={login.clear} />
        </>
      )}
      <form id={formId} className="mt-5 flex flex-col gap-4" onSubmit={(e) => void submit(e)}>
        <label className="flex flex-col gap-2 text-sm font-medium text-subtext">
          {settings?.configured ? m.settings_replace_token() : m.settings_new_token()}
          <Input
            type="password"
            value={token}
            onChange={(e) => setToken(e.target.value)}
            placeholder={settings?.maskedToken ?? m.settings_page_hf()}
            autoComplete="off"
          />
        </label>
        {error && <div className="error">{error}</div>}
        <DialogActions className="flex justify-end gap-2">
          <Button type="button" disabled={busy || (!settings && !loadError)} onClick={() => void refresh()}>
            <RefreshCw size={14} /> {refreshing ? m.common_checking() : m.settings_check_again()}
          </Button>
          <Button variant="primary" type="submit" form={formId} disabled={!token.trim() || busy || (!settings && !loadError)}>
            {saving ? m.settings_validating() : m.common_save()}
          </Button>
        </DialogActions>
      </form>
    </>
  );
}
