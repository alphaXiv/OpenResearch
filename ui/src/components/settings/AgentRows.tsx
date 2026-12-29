import { useRef, useState, type ReactNode } from "react";
import { useWorkspace } from "@/hooks/useWorkspace";
import { cn } from "@/components/ui/cn";
import { AgentIconButton, AgentIconTile, type Logo } from "./AgentIcon";
import { useMutation, useQuery } from "@tanstack/react-query";
import { mutUpdateUiState } from "@/mutations/settings";
import { ChevronDown, RefreshCw, X } from "lucide-react";
import { fmtNumber, type AgentIcon, tidyModelName, type HarnessModel, type LocalModelConnection } from "@/api/api";
import { m } from "@/paraglide/messages.js";
import { ltr } from "@/utils/i18n";
import { endpointMark, FREE_MODELS_MARK } from "@/components/chat/pickerAgents";
import { logoMark, ModelMark, modelLab } from "./HarnessLogo";
import { agentModelLines, modelsAvailable } from "@/utils/chat/modelSelection";
import { Button, IconButton, Input, Switch, Tooltip } from "@/components/ui";
import { showAlert } from "@/utils/showAlert";
import { AGENT_ROW_CLASS_NAME, AGENT_CARD_CLASS_NAME, KV_CLASS_NAME } from "./settingsClassNames";

function AgentRowButton({ expanded, controls, onToggle, mark, name, detail, warn, spaceForAction }: {
  expanded: boolean;
  controls: string;
  onToggle: () => void;
  mark: ReactNode;
  name: string;
  detail: ReactNode;
  warn: boolean;
  spaceForAction: boolean;
}) {
  return (
    <button
      type="button"
      onClick={onToggle}
      aria-expanded={expanded}
      aria-controls={controls}
      className={cn(AGENT_ROW_CLASS_NAME, "w-full text-start text-text hover:bg-surface focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus focus-visible:outline-offset-[-2px]")}
    >
      {mark}
      <span className={cn("flex min-w-0 flex-1 flex-col gap-0.5", spaceForAction && "me-26")}>
        <span className="font-medium">{name}</span>
        <span dir="auto" className={cn("wrap-anywhere text-sm", warn ? "text-accent-amber" : "text-subtext")}>{detail}</span>
      </span>
      <ChevronDown size={16} aria-hidden="true" className={cn("shrink-0 text-muted", expanded && "rotate-180")} />
    </button>
  );
}

export type RecordChanges = { name?: string; icon?: AgentIcon; logo?: string | null };

export function ModelCount({ harness, models }: { harness: string; models: HarnessModel[] }) {
  const lines = agentModelLines(harness, models);
  const shown = lines.slice(0, 15).map((line) => tidyModelName(line.label));
  const more = lines.length - shown.length;
  return (
    <Tooltip content={[...shown, ...(more > 0 ? [m.add_agent_models_more({ count: fmtNumber(more) })] : [])].join("\n")} className="rounded-sm">
      <span className="underline decoration-muted decoration-dotted underline-offset-4">{modelsAvailable(lines.length)}</span>
    </Tooltip>
  );
}

export function RecordRow({ expandable, expanded, controls, onToggle, icon, brand, logo, name, detail, off = false, warn, action, onRemove, onSave, children }: {
  expandable: boolean;
  expanded: boolean;
  controls: string;
  onToggle: () => void;
  icon: AgentIcon;
  brand: Logo;
  logo?: string;
  name: string;
  detail: ReactNode;
  off?: boolean;
  warn: boolean;
  action: ReactNode;
  onRemove?: () => void;
  onSave: (changes: RecordChanges) => Promise<void>;
  children: ReactNode;
}) {
  const [picked, setPicked] = useState<{ icon: AgentIcon; logo?: string | null } | null>(null);
  const [draft, setDraft] = useState<string | null>(null);
  const latestIcon = useRef(0);
  const shownLogo = picked?.logo === undefined ? logo : picked.logo ?? undefined;
  const shownBrand = (picked?.logo && logoMark(picked.logo)) || brand;
  const shownDetail = off && !warn ? m.settings_agent_off() : detail;
  const save = (changes: RecordChanges) => onSave(changes).catch((error: unknown) => showAlert(error instanceof Error ? error.message : String(error), "error"));
  const rename = () => {
    const next = draft?.trim();
    if (!next || next === name) { setDraft(null); return; }
    void save({ name: next }).finally(() => setDraft(null));
  };

  if (!expandable && !warn) {
    return (
      <div className={AGENT_CARD_CLASS_NAME}>
        <div className={AGENT_ROW_CLASS_NAME}>
          <AgentIconTile icon={icon} brand={brand} outline={false} />
          <span className="flex min-w-0 flex-1 flex-col gap-0.5">
            <span className="font-medium">{name}</span>
            <span dir="auto" className="wrap-anywhere text-sm text-subtext">{shownDetail}</span>
          </span>
          {(action || onRemove) && (
            <div className="flex shrink-0 items-center gap-2">
              {action}
              {onRemove && (
                <Tooltip interactive content={m.settings_remove_agent({ name: ltr(name) })}>
                  <IconButton className="[&:hover:not(:disabled)]:text-accent-red" aria-label={m.settings_remove_agent({ name: ltr(name) })} aria-haspopup="dialog" onClick={onRemove}>
                    <X size={16} />
                  </IconButton>
                </Tooltip>
              )}
            </div>
          )}
        </div>
      </div>
    );
  }
  return (
    <div className={AGENT_CARD_CLASS_NAME}>
      <div className="relative">
        <AgentRowButton expanded={expanded} controls={controls} onToggle={onToggle} mark={<AgentIconTile icon={picked?.icon ?? icon} brand={shownBrand} />} name={draft?.trim() || name} detail={shownDetail} warn={warn} spaceForAction={Boolean(action)} />
        {action && <div className="absolute end-10.25 top-1/2 flex -translate-y-1/2 items-center gap-2">{action}</div>}
      </div>
      <div id={controls} hidden={!expanded} className="px-3.5 pb-4 pt-2">
        {expanded && (
          <>
            <div className="mb-4 flex items-end gap-3">
              <AgentIconButton
                value={picked?.icon ?? icon}
                brand={shownBrand}
                logo={shownLogo}
                onChange={(next, nextLogo) => {
                  const pick = ++latestIcon.current;
                  setPicked({ icon: next, logo: nextLogo });
                  void save({ icon: next, ...(nextLogo !== undefined ? { logo: nextLogo } : {}) }).finally(() => { if (latestIcon.current === pick) setPicked(null); });
                }}
              />
              <label className="grid min-w-0 flex-1 gap-1 text-sm text-subtext">
                <span>{m.agent_name()}</span>
                <Input
                  value={draft ?? name}
                  maxLength={80}
                  onChange={(event) => setDraft(event.target.value)}
                  onBlur={rename}
                  onKeyDown={(event) => {
                    if (event.key === "Enter") event.currentTarget.blur();
                    else if (event.key === "Escape") setDraft(null);
                  }}
                />
              </label>
            </div>
            {children}
          </>
        )}
      </div>
    </div>
  );
}

export function EndpointRow({ connection, harnessReady, availableModels, checking, unknown, disabled, action, onSave, onRemove, ...row }: {
  expandable: boolean;
  expanded: boolean;
  controls: string;
  onToggle: () => void;
  off: boolean;
  action: ReactNode;
  connection: LocalModelConnection;
  harnessReady: boolean;
  availableModels: string[];
  checking: boolean;
  unknown: boolean;
  disabled: boolean;
  onSave: (changes: RecordChanges) => Promise<void>;
  onRemove: () => void;
}) {
  const { checkLocalModel } = useWorkspace().api;
  const { refreshHarnesses } = useWorkspace().queries;

  const probe = useMutation({ mutationFn: async () => {
    try { await checkLocalModel(connection.id); }
    finally { await refreshHarnesses(true); }
  } });
  const modelIds = Object.keys(connection.models);
  const connected = modelIds.length > 0 && harnessReady && modelIds.every((id) => availableModels.includes(`${connection.id}/${id}`));
  const pending = probe.isPending || checking;
  const status = pending ? m.common_checking() : unknown ? m.settings_page_unknown() : connected ? m.local_models_connected() : m.model_picker_unavailable();
  return (
    <RecordRow
      {...row}
      {...endpointMark(connection)}
      name={connection.name}
      detail={[status, modelIds.join(", ")].filter(Boolean).join(" · ")}
      warn={!pending && !unknown && !connected && !row.off}
      action={action}
      logo={connection.logo ?? undefined}
      onRemove={disabled ? undefined : onRemove}
      onSave={onSave}
    >
      <div className={cn(KV_CLASS_NAME, "[&_.v]:text-sm")}>
        <span className="k">{m.local_models_address()}</span>
        <span className="v">{connection.baseUrl}</span>
        <span className="k">{m.settings_page_agent_models()}</span>
        <span className="v">{modelIds.join(", ") || m.settings_none()}</span>
      </div>
      {probe.error && !connected && <p className="mt-2 mb-0 text-sm text-accent-red" role="alert">{probe.error.message}</p>}
      <div className="mt-3 flex items-center gap-2">
        <Button size="small" disabled={disabled || probe.isPending} onClick={() => probe.mutate()}><RefreshCw size={14} />{m.onboarding_re_check()}</Button>
        <Button size="small" disabled={disabled} onClick={onRemove} aria-haspopup="dialog">{m.chat_panel_remove()}</Button>
      </div>
    </RecordRow>
  );
}

const FEATURED_FREE_LABS: readonly string[] = ["deepseek", "thinkingmachines"];

export type FreeModelsInstall = { error: string | null; onInstall: () => void };

export function FreeModelsRow({ expandable = true, models, locked, install, onChange }: {
  expandable?: boolean;
  models: HarnessModel[];
  locked: boolean;
  install?: FreeModelsInstall;
  onChange: () => void;
}) {
  const workspace = useWorkspace();
  const { data: uiState } = useQuery(workspace.queries.getUiStateQuery());
  if (!uiState) return null;
  const end = expandable ? "me-6.5" : undefined;

  const labRank = (model: HarnessModel) => {
    const rank = FEATURED_FREE_LABS.indexOf(modelLab(model, "opencode") ?? "");
    return rank < 0 ? FEATURED_FREE_LABS.length : rank;
  };
  const named = agentModelLines("opencode", models)
    .filter((line) => modelLab(line.offers[0].model, "opencode"))
    .sort((a, b) => labRank(a.offers[0].model) - labRank(b.offers[0].model))
    .slice(0, 2);
  const slot = "\u0000";
  const sentence = m.settings_free_models_list({ first: slot, second: slot }).split(slot);
  const description = named.length === 2 ? sentence.flatMap((text, index) => {
    const line = named.at(index);
    const model = line && (
      <span key={line.key} className="inline-flex items-center gap-1 align-bottom text-text">
        <ModelMark model={line.offers[0].model} harness="opencode" size={12} />{tidyModelName(line.label)}
      </span>
    );
    return model ? [text, model] : [text];
  }) : m.settings_free_models_description();
  return (
    <div className={AGENT_CARD_CLASS_NAME}>
      <div className={AGENT_ROW_CLASS_NAME}>
        <AgentIconTile {...FREE_MODELS_MARK} outline={expandable} />
        <div className="flex min-w-0 flex-1 flex-col gap-0.5">
          <div className="font-medium">{m.settings_free_models()}</div>
          <p className={cn("m-0 text-sm text-pretty", install?.error ? "text-accent-amber" : "text-subtext")}>{install?.error ?? description}</p>
        </div>
        {install ? (
          <Button size="small" className={end} onClick={install.onInstall}>{install.error ? m.app_retry() : m.harness_setup_install()}</Button>
        ) : locked && uiState.opencodeFreeModels ? (
          <Tooltip interactive content={m.settings_free_models_locked()} className={cn("rounded-full", end)}>
            <Switch type="button" className="cursor-default opacity-45" checked aria-disabled aria-label={m.settings_free_models()} aria-description={m.settings_free_models_locked()} />
          </Tooltip>
        ) : (
          <Switch
            type="button"
            className={end}
            checked={uiState.opencodeFreeModels}
            aria-label={m.settings_free_models()}
            onClick={() => mutUpdateUiState.runWithOptions(workspace, { opencodeFreeModels: !uiState.opencodeFreeModels }, { onSuccessData: onChange })}
          />
        )}
      </div>
    </div>
  );
}
