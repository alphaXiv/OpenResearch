import { useWorkspace } from "@/hooks/useWorkspace";
import { useQuery } from "@tanstack/react-query";
import { useMutate } from "@clo/react-mutation";
import { mutSetTelemetry } from "@/mutations/settings";
import { Info } from "lucide-react";
import { m } from "@/paraglide/messages.js";
import { LoadingRow, Spinner, Switch, Tooltip } from "@/components/ui";
import { SETTINGS_CARD_CLASS_NAME, PROJECT_DEFAULT_ROW_CLASS_NAME } from "./settingsClassNames";

export function TelemetryTab() {
  const workspace = useWorkspace();

  const settingsQuery = useQuery(workspace.queries.getTelemetryQuery());
  const settings = settingsQuery.data ?? null;
  const save = useMutate(mutSetTelemetry);
  const failure: unknown = save.error ?? settingsQuery.error;
  const failureText = failure instanceof Error ? failure.message : String(failure);
  const error = failure ? failureText : null;

  return (
    <>
      <h2>{m.settings_page_usage_analytics()}</h2>
      {!settings ? (
        error ? <div className="error">{error}</div> : <LoadingRow><Spinner /> {m.settings_page_loading()}</LoadingRow>
      ) : (
        <div className={`${SETTINGS_CARD_CLASS_NAME} mt-3`}>
          <div className={PROJECT_DEFAULT_ROW_CLASS_NAME}>
            <div>
              <div className="project-default-title inline-flex items-center gap-1.5 text-base font-medium">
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
              <p>{m.settings_page_no_code_prompts_file_contents_or_account_identifiers()}</p>
            </div>
            <Switch
              type="button"
              checked={settings.enabled}
              aria-label={m.settings_page_anonymous_usage_analytics()}
              disabled={settings.locked}
              onClick={() => save.run(workspace, !settings.preferenceEnabled)}
            />
          </div>
          {error && <div className="error">{error}</div>}
        </div>
      )}
    </>
  );
}
