import { useWorkspace } from "@/hooks/useWorkspace";
import { useQuery } from "@tanstack/react-query";
import { useMutate } from "@clo/react-mutation";
import { mutSetTelemetry } from "@/mutations/settings";
import { Info } from "lucide-react";
import { m } from "@/paraglide/messages.js";
import { LoadingRow, Spinner, Switch, Tooltip } from "@/components/ui";
import { errorText } from "@/utils/errorText";
import { SettingsCard } from "./SettingsCard";
import { SettingsRow, SettingsRowDescription } from "./SettingsRow";

export function TelemetryTab() {
  const workspace = useWorkspace();

  const settingsQuery = useQuery(workspace.queries.getTelemetryQuery());
  const settings = settingsQuery.data ?? null;
  const save = useMutate(mutSetTelemetry);
  const failure: unknown = save.error ?? settingsQuery.error;
  const error = failure ? errorText(failure) : null;

  if (!settings) return error ? <div>{error}</div> : <LoadingRow><Spinner /> {m.settings_page_loading()}</LoadingRow>;

  return (
    <SettingsCard className="mt-3">
      <SettingsRow>
        <div>
          <div className="inline-flex items-center gap-1.5 text-base font-medium">
            {m.settings_page_anonymous_usage_analytics()}
            {settings.locked && settings.reason && (
              <Tooltip
                content={`${m.settings_page_currently_off()} ${settings.reason}.`}
                className="text-subtext"
              >
                <Info size={16} />
              </Tooltip>
            )}
          </div>
          <SettingsRowDescription>{m.settings_page_no_code_prompts_file_contents_or_account_identifiers()}</SettingsRowDescription>
        </div>
        <Switch
          type="button"
          checked={settings.enabled}
          aria-label={m.settings_page_anonymous_usage_analytics()}
          disabled={settings.locked}
          onClick={() => save.run(workspace, !settings.preferenceEnabled)}
        />
      </SettingsRow>
      {error && <div className="text-base text-accent-red whitespace-pre-wrap">{error}</div>}
    </SettingsCard>
  );
}
