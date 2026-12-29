import { useWorkspace } from "@/hooks/useWorkspace";
import { useQuery } from "@tanstack/react-query";
import { mutUpdateUiState } from "@/mutations/settings";
import { MessageSquare } from "lucide-react";
import { modelLabel, tidyModelName } from "@/api/api";
import { m } from "@/paraglide/messages.js";
import { OptionPicker } from "@/components/chat/ModelPicker";
import { ModelMark } from "./HarnessLogo";
import { ModelSettings } from "./ModelSettings";
import { Switch } from "@/components/ui";
import { SettingsRow, SettingsRowDescription } from "./SettingsRow";
import { AgentList } from "./AgentList";

export function AgentsTab({ remote }: { remote: boolean }) {
  return (
    <>
      <AgentList remote={remote} />
      <NestedDelegationRow />
      <RunWatchingRow />
      <AutoReviewerRow />
      <ModelSettings heading={<h3 className="mt-8 mb-2 text-sm font-medium text-subtext">{m.settings_models()}</h3>} />
    </>
  );
}

function NestedDelegationRow() {
  const workspace = useWorkspace();
  const { data: uiState } = useQuery(workspace.queries.getUiStateQuery());
  if (!uiState) return null;
  return (
    <SettingsRow className="mt-4">
      <div>
        <div className="text-base font-medium">{m.settings_nested_subagents()}</div>
        <SettingsRowDescription>{m.settings_nested_subagents_description()}</SettingsRowDescription>
      </div>
      <Switch
        type="button"
        checked={uiState.nestedDelegation}
        aria-label={m.settings_nested_subagents()}
        onClick={() => mutUpdateUiState.run(workspace, { nestedDelegation: !uiState.nestedDelegation })}
      />
    </SettingsRow>
  );
}

function RunWatchingRow() {
  const workspace = useWorkspace();
  const { data: uiState } = useQuery(workspace.queries.getUiStateQuery());
  if (uiState?.runWatching === undefined) return null;
  return (
    <>
      <SettingsRow className="mt-4">
        <div>
          <div className="text-base font-medium">{m.settings_watch_runs()}</div>
          <SettingsRowDescription>{m.settings_watch_runs_sends()}</SettingsRowDescription>
        </div>
        <Switch
          type="button"
          checked={uiState.runWatching}
          aria-label={m.settings_watch_runs()}
          onClick={() => mutUpdateUiState.run(workspace, { runWatching: !uiState.runWatching })}
        />
      </SettingsRow>
      {"keepResearching" in uiState && (
        <SettingsRow className="mt-4">
          <div>
            <div className="text-base font-medium">{m.settings_let_agents_keep_researching()}</div>
            <SettingsRowDescription>{m.settings_let_agents_keep_researching_description()}</SettingsRowDescription>
          </div>
          <Switch
            type="button"
            checked={uiState.keepResearching}
            aria-label={m.settings_let_agents_keep_researching()}
            onClick={() => mutUpdateUiState.run(workspace, { keepResearching: !uiState.keepResearching })}
          />
        </SettingsRow>
      )}
    </>
  );
}

function AutoReviewerRow() {
  const workspace = useWorkspace();
  const { data: uiState } = useQuery(workspace.queries.getUiStateQuery());
  const { data: harnesses } = useQuery(workspace.queries.getHarnessesQuery());
  const opencode = harnesses?.find((h) => h.id === "opencode");
  if (!uiState || !opencode?.agentReady) return null;
  const labels = opencode.models.map((model) => tidyModelName(model.displayName ?? modelLabel(model.id)));
  const choices = [
    { id: "", label: m.settings_auto_reviewer_same() },
    ...opencode.models.map((model, index) => ({
      id: model.id,
      label: labels.filter((label) => label === labels[index]).length > 1 ? `${labels[index]} · ${model.id.split("/")[0]}` : labels[index],
    })),
  ];
  return (
    <SettingsRow className="mt-4">
      <div>
        <div className="text-base font-medium">{m.settings_auto_reviewer()}</div>
        <SettingsRowDescription>{m.settings_auto_reviewer_description()}</SettingsRowDescription>
      </div>
      <div className="w-64 shrink-0">
        <OptionPicker
          choices={choices}
          value={uiState.opencodeReviewModel ?? ""}
          searchPlaceholder={m.model_picker_search_models()}
          title={m.settings_auto_reviewer()}
          header={m.settings_auto_reviewer()}
          renderIcon={(choice) => {
            const model = opencode.models.find((item) => item.id === choice.id);
            return model ? <ModelMark model={model} harness="opencode" size={16} /> : <MessageSquare size={16} className="block shrink-0 text-muted" aria-hidden="true" />;
          }}
          variant="field"
          floating
          dropDown
          onSelect={(id) => mutUpdateUiState.run(workspace, { opencodeReviewModel: id })}
        />
      </div>
    </SettingsRow>
  );
}
