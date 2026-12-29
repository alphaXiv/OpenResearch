import { useRef, useState } from "react";
import { useWorkspace } from "@/hooks/useWorkspace";
import { useQuery } from "@tanstack/react-query";
import { useMutate } from "@clo/react-mutation";
import { mutSetBugReports, mutSetReleaseChannel, mutSetAutoUpdate, mutInstallCli, mutApplyUpdate } from "@/mutations/settings";
import type { InstallChannel } from "@/api/api";
import type { InstalledCli } from "@/api/api.gen";
import { releaseNotesUrl, useRestartApp, useUpdateStatus } from "@/components/layout/UpdateBanner";
import { bugReportsOffered } from "@/utils/bugReport";
import { useRuntime } from "@/components/layout/RemoteRuntime";
import { m } from "@/paraglide/messages.js";
import { ltr } from "@/utils/i18n";
import { Button, LoadingRow, SEGMENTED_CLASS_NAME, Spinner, Switch } from "@/components/ui";
import { errorText } from "@/utils/errorText";
import { SettingsCard } from "./SettingsCard";
import { SettingsRow, SettingsRowDescription } from "./SettingsRow";
import { KeyValueList, KeyValue } from "./KeyValueList";

const CHANNEL_LABELS: Record<InstallChannel, () => string> = {
  installer: m.updates_channel_installer,
  "app-bundle": m.updates_channel_app,
  appimage: m.updates_channel_appimage,
  portable: m.updates_channel_portable,
  cargo: m.updates_channel_cargo,
  homebrew: m.updates_channel_homebrew,
  nix: m.updates_channel_nix,
  unknown: m.updates_channel_unknown,
};

const MANUAL_UPDATE_HINT: Partial<Record<InstallChannel, () => string>> = {
  cargo: m.updates_hint_cargo,
  homebrew: m.updates_hint_homebrew,
  nix: m.updates_hint_nix,
};

export function UpdatesTab() {
  const workspace = useWorkspace();
  const { showConfirmDialog } = workspace.dialogs;

  const { status, error: loadError } = useUpdateStatus();
  const runtime = useRuntime();
  const [busy, setBusy] = useState<"apply" | "cli" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const channelGroupRef = useRef<HTMLDivElement>(null);
  const restart = useRestartApp(status);
  const locked = busy !== null || restart.restarting;

  if (!status) {
    return loadError ? (
      <SettingsCard>
        <div className="text-base text-accent-red whitespace-pre-wrap">{loadError}</div>
      </SettingsCard>
    ) : (
      <LoadingRow>
        <Spinner /> {m.settings_page_loading()}
      </LoadingRow>
    );
  }

  const run = async (which: "apply" | "cli", action: () => Promise<unknown>) => {
    setBusy(which);
    setError(null);
    try {
      await action();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(null);
    }
  };

  const showError = (e: unknown) => setError(errorText(e));

  const applyChannel = (channel: "stable" | "canary") => {
    setError(null);
    mutSetReleaseChannel.runWithOptions(workspace, channel, { onError: showError });
    requestAnimationFrame(() => {
      const group = channelGroupRef.current;
      if (group?.contains(document.activeElement)) group.querySelector<HTMLButtonElement>(`[data-channel="${channel}"]`)?.focus();
    });
  };

  const changeChannel = (channel: "stable" | "canary") => {
    if (locked || status.releaseChannel === channel) return;
    if (channel === "canary") showConfirmDialog({
      title: m.settings_canary_confirm_title(),
      description: m.settings_canary_confirm_description(),
      confirmLabel: m.settings_canary_confirm_action(),
      onCancel: "close",
      onConfirm: async () => {
        setError(null);
        await mutSetReleaseChannel.runAsHeadlessPromise(workspace, "canary", {});
      },
    });
    else applyChannel(channel);
  };

  return (
    <SettingsCard className="mt-3">
      <KeyValueList className="pb-3.5">
        <KeyValue label={m.settings_page_version()}>{status.current}</KeyValue>
        <KeyValue label={m.settings_page_latest()}>{status.latest ?? "—"}</KeyValue>
        <KeyValue label={m.settings_page_install()}>{CHANNEL_LABELS[status.channel]()}</KeyValue>
      </KeyValueList>

      {status.restartRequired && (
        <SettingsRow>
          <div>
            <div className="text-base font-medium">
              {m.settings_page_restart_to_finish_updating()}
            </div>
            <SettingsRowDescription>
              {restart.error
                ? m.update_banner_restart_failed({ error: restart.error })
                : m.settings_restart_version({ installed: ltr(status.installedVersion ?? "—"), current: ltr(status.current) })}
            </SettingsRowDescription>
          </div>
          {status.canRestart && (
            <Button
              size="small"
              type="button"
              disabled={locked}
              onClick={restart.restart}
            >
              {restart.restarting ? m.update_banner_restarting() : m.update_banner_restart()}
            </Button>
          )}
        </SettingsRow>
      )}

      {status.selfUpdates ? (
        <>
          {status.releaseChannelsAvailable && (
            <SettingsRow>
              <div>
                <div className="text-base font-medium">{m.settings_update_channel()}</div>
                <SettingsRowDescription>{status.releaseChannel === "stable" ? m.settings_update_stable_description() : m.settings_update_canary_description()}</SettingsRowDescription>
              </div>
              <div ref={channelGroupRef} className={SEGMENTED_CLASS_NAME} role="radiogroup" aria-label={m.settings_update_channel()}
                aria-disabled={locked}
                onKeyDown={(event) => {
                  if (locked || !["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown"].includes(event.key)) return;
                  event.preventDefault();
                  const next = status.releaseChannel === "stable" ? "canary" : "stable";
                  changeChannel(next);
                }}>
                {(["stable", "canary"] as const).map((channel) => (
                  <button key={channel} type="button" role="radio" data-channel={channel}
                    aria-checked={status.releaseChannel === channel} tabIndex={status.releaseChannel === channel ? 0 : -1}
                    className={status.releaseChannel === channel ? "active" : ""}
                    onClick={() => changeChannel(channel)}>
                    {channel === "stable" ? m.settings_update_channel_stable() : m.settings_update_channel_canary()}
                  </button>
                ))}
              </div>
            </SettingsRow>
          )}
          <SettingsRow>
            <div>
              <div className="text-base font-medium">
                {m.settings_page_install_updates_automatically()}
              </div>
              <SettingsRowDescription>
                {m.settings_page_new_releases_are_downloaded_and_installed_in_the()}
                {status.envDisabled &&
                  m.settings_updates_disabled_by_env()}
              </SettingsRowDescription>
            </div>
            <Switch
              type="button"
              checked={status.autoUpdate}
              aria-label={m.settings_page_install_updates_automatically()}
              disabled={locked}
              onClick={() => {
                setError(null);
                mutSetAutoUpdate.runWithOptions(workspace, !status.autoUpdate, { onError: showError });
              }}
            />
          </SettingsRow>
          <SettingsRow>
            <div>
              <div className="text-base font-medium">
                {status.waitingForStable ? m.settings_waiting_for_stable() : status.waitingForCanary ? m.settings_waiting_for_canary() : status.updateAvailable ? m.settings_update_to_version({ version: ltr(status.latest ?? "—") }) : m.settings_check_for_updates()}
              </div>
              <SettingsRowDescription>
                {status.waitingForStable
                  ? m.settings_stable_catches_up()
                  : status.waitingForCanary
                  ? m.settings_canary_catches_up()
                  : status.updateAvailable
                  ? m.settings_install_release_now()
                  : m.settings_checks_automatically()}
                {status.updateAvailable && status.latestTag && (
                  <> <a href={releaseNotesUrl(status.latestTag)} target="_blank" rel="noreferrer" className="underline">{m.settings_release_notes()}</a></>
                )}
              </SettingsRowDescription>
            </div>
            <Button size="small"
              type="button"

              disabled={locked}
              onClick={() => void run("apply", () => mutApplyUpdate.runAsHeadlessPromise(workspace, {}))}
            >
              {busy === "apply"
                ? m.chat_working()
                : status.updateAvailable
                  ? m.settings_update_now()
                  : m.settings_check_now()}
            </Button>
          </SettingsRow>
        </>
      ) : (
        <SettingsRow>
          <div>
            <div className="text-base font-medium">
              {m.settings_page_orx_can_t_update_this_install()}
            </div>
            <SettingsRowDescription>
              {MANUAL_UPDATE_HINT[status.channel]?.() ??
                m.settings_reinstall_for_updates()}
            </SettingsRowDescription>
          </div>
        </SettingsRow>
      )}

      {status.channel === "app-bundle" && (
        <InstallCliRow busy={busy} disabled={locked} run={run} />
      )}
      {bugReportsOffered(runtime, status) && <BugReportsRow />}
      {error && <div className="text-base text-accent-red whitespace-pre-wrap">{error}</div>}
    </SettingsCard>
  );
}

function BugReportsRow() {
  const workspace = useWorkspace();
  const settings = useQuery(workspace.queries.getBugReportsQuery());
  const save = useMutate(mutSetBugReports);
  const failure: unknown = save.error ?? settings.error;
  const label = m.settings_bug_reports_linear();

  return (
    <SettingsRow>
      <div>
        <div className="text-base font-medium">{label}</div>
        <SettingsRowDescription>{m.settings_bug_reports_linear_description()}</SettingsRowDescription>
        {failure ? <div>{errorText(failure)}</div> : null}
      </div>
      <Switch
        type="button"
        checked={settings.data?.linear ?? false}
        aria-label={label}
        disabled={!settings.data}
        onClick={() => settings.data && save.run(workspace, !settings.data.linear)}
      />
    </SettingsRow>
  );
}

function InstallCliRow({
  busy,
  disabled,
  run,
}: {
  busy: "apply" | "cli" | null;
  disabled: boolean;
  run: (which: "cli", action: () => Promise<unknown>) => Promise<void>;
}) {
  const workspace = useWorkspace();

  const [result, setResult] = useState<InstalledCli | null>(null);
  const [needsForce, setNeedsForce] = useState(false);

  const install = (force: boolean) =>
    void run("cli", () =>
      mutInstallCli.runAsHeadlessPromise(workspace, force, {})
        .then((r) => {
          setResult(r);
          setNeedsForce(false);
        })
        .catch((e: unknown) => {
          const message: unknown = typeof e === "object" && e !== null && "message" in e ? e.message : undefined;
          setNeedsForce(!force && String(message ?? e).includes("--force"));
          throw e;
        }),
    );

  return (
    <SettingsRow>
      <div>
        <div className="text-base font-medium">
          {m.settings_install_cli_title({ command: ltr("orx") })}
        </div>
        {result ? (
          <SettingsRowDescription>
            {result.alreadyCurrent
              ? m.settings_cli_already_linked({ link: ltr(result.link) })
              : m.settings_cli_linked({ link: ltr(result.link) })}
            {!result.onPath && m.settings_add_to_path({ directory: ltr(result.dir) })}
          </SettingsRowDescription>
        ) : (
          <SettingsRowDescription>
            {m.settings_install_cli_description({ command: ltr("orx") })}
          </SettingsRowDescription>
        )}
      </div>
      <Button size="small"
        type="button"

        disabled={disabled}
        onClick={() => install(needsForce)}
      >
        {busy === "cli" ? m.chat_working() : needsForce ? m.settings_replace_anyway() : result ? m.settings_relink() : m.settings_install()}
      </Button>
    </SettingsRow>
  );
}
