import {
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactElement,
} from "react";
import { WorkspaceDomContext } from "@/components/ui/WorkspaceDom";
import { useRuntime } from "@/components/layout/RemoteRuntime";
import { useWorkspace } from "@/hooks/useWorkspace";
import { mutUpdateUiState } from "@/mutations/settings";
import { EscapeScope } from "@/components/ui/EscapeScope";
import { useQuery } from "@tanstack/react-query";
import { Popover } from "@base-ui/react/popover";
import { DirectionProvider } from "@base-ui/react/direction-provider";

import { m } from "@/paraglide/messages.js";
import { ChevronDown, Settings } from "lucide-react";
import {
  modelLabel,
  reconcileReasoning,
  reconcileServiceTier,
  type Harness,
  type LocalModelConnection,
  type OpenCodeProvider,
  type OptionChoice,
  type UiState,
} from "@/api/api";
import type { NativeOption } from "@/utils/chat/acp";
import { HarnessLogo, ModelMark } from "@/components/settings/HarnessLogo";

import { Button, IconButton, Tooltip } from "@/components/ui";
import { cn } from "@/components/ui/cn";

import { harnessDisplayName, harnessKey, keepsUnlistedModel, selectionHarness, type ModelSelection } from "@/utils/chat/modelSelection";
import { defaultOffer, newLines } from "@/utils/chat/modelLines";
import { AgentIconTile } from "@/components/settings/AgentIcon";
import { EffortMenu } from "./EffortMenu";
import { ModelCallout, modelCallouts, type Callout } from "./ModelCallout";
import { lineName, lineSection, ModelList, offerOn, type PickedFrom, type PickerLine } from "./ModelList";
import { harnessMark, listedSignedOut, pickerLines, type PickerAgent } from "./pickerAgents";
import { PermissionMenu } from "./PermissionMenu";
import { PILL } from "./pickerStyles";
import { useAgentSignIn } from "@/components/settings/HarnessSetupDialog";
import { isImeKey } from "@/utils/imeKey";

const MODEL_MORE_CLASS_NAME = [
  "model-more [&_code]:font-mono [&_code]:text-xs",
  "[&_code]:bg-surface [&_code]:border [&_code]:border-border-variant",
  "[&_code]:rounded-xs [&_code]:py-px [&_code]:px-1 [&_code]:whitespace-nowrap",
  "pt-1 px-2 pb-2 text-sm text-muted",
].join(" ");

export function ModelPicker({
  value,
  onSelect,
  onOpenSettings,
  permissionChoices = [],
  defaultPermissionId,
  onSelectPermission,
  reasoningChoices = [],
  defaultReasoningId,
  onSelectReasoning,
  disabled = false,
  openRequest = 0,
  className,
  sessionHarness,
  nativeOptions = [],
  onSelectNativeOption,
  canNudge = false,
  trigger,
}: {
  value: ModelSelection | null;
  onSelect: (value: ModelSelection) => void;
  onOpenSettings: () => void;
  permissionChoices?: OptionChoice[];
  defaultPermissionId?: string | null;
  onSelectPermission?: (id: string) => void;
  reasoningChoices?: OptionChoice[];
  defaultReasoningId?: string | null;
  onSelectReasoning?: (id: string) => void;
  disabled?: boolean;
  openRequest?: number;
  className?: string;
  sessionHarness?: Harness;
  nativeOptions?: NativeOption[];
  onSelectNativeOption?: (optionId: string, value: string) => void;
  canNudge?: boolean;
  trigger?: ReactElement;
}) {
  const { portalContainer } = useContext(WorkspaceDomContext);

  const workspace = useWorkspace();
  const runtime = useRuntime();
  const { getHarnessesQuery, getOpenCodeProvidersQuery, getLocalModelsQuery, getUiStateQuery, getModelFeedQuery } = workspace.queries;

  const { data: catalog = EMPTY_HARNESSES, isPending: catalogLoading } = useQuery(getHarnessesQuery());
  const { data: providers = EMPTY_PROVIDERS } = useQuery(getOpenCodeProvidersQuery());
  const { data: endpoints = EMPTY_ENDPOINTS } = useQuery(getLocalModelsQuery());
  const { data: uiState } = useQuery(getUiStateQuery());
  const { data: feed } = useQuery(getModelFeedQuery());
  const pickedHarness = value?.harness;
  const pickedProfile = value?.profile;
  const pickedModel = value?.model;
  const { harnesses, agents, selectedHarness, selectedModel, selectedAgent, lines, selectedLine } = useMemo(
    () => pickerLines(
      { catalog, providers, endpoints, hiddenModels: uiState?.hiddenModels ?? EMPTY_IDS },
      pickedHarness ? { harness: pickedHarness, profile: pickedProfile, model: pickedModel ?? null } : null,
      sessionHarness,
    ),
    [catalog, providers, endpoints, uiState?.hiddenModels, pickedHarness, pickedProfile, pickedModel, sessionHarness],
  );
  const favorites = useMemo(() => new Set(uiState?.favoriteModels ?? []), [uiState]);
  const releases = feed?.releases ?? NO_RELEASES;
  const released = newLines(lines, releases, Date.now());
  const [menu, setMenu] = useState<"model" | "effort" | "permissions" | null>(null);
  const [filter, setFilter] = useState("");
  const signIn = useAgentSignIn();
  const signedOut = catalog.filter((h) => listedSignedOut(h) && !h.off).flatMap((h) => {
    const name = h.profile?.name ?? harnessDisplayName(h);
    const open = signIn(h);
    return open && name.toLowerCase().includes(filter.trim().toLowerCase()) ? [{ h, name, open }] : [];
  });
  const modelTriggerRef = useRef<HTMLButtonElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const handledOpenRequest = useRef(openRequest);

  const close = () => {
    setMenu(null);
    setFilter("");
    setPointAt(undefined);
    modelTriggerRef.current?.focus();
  };

  const callouts = modelCallouts({ nudge: feed?.nudge, releases, lines, released, uiState });
  const seenNudges = uiState?.seenNudges;
  const callout = canNudge && runtime.buildChannel !== "development" && !disabled && seenNudges && !calledOut.has(workspace) ? callouts.find(({ id, line }) => !seenNudges.includes(id) && line !== selectedLine) : undefined;
  const leaving = useRef<number>(undefined);
  useEffect(() => () => clearTimeout(leaving.current), []);

  const dismissCallout = (expand = false) => {
    clearTimeout(leaving.current);
    if (!callout || !seenNudges) return;
    calledOut.add(workspace);
    reportCallout(callout, expand ? "opened" : "dismissed");
    const saved: Partial<Pick<UiState, "collapsedModelSections">> = uiState;
    const collapsed = saved.collapsedModelSections ?? EMPTY_IDS;
    const section = lineSection(callout.line);
    mutUpdateUiState.run(workspace, {
      seenNudges: [...seenNudges, callout.id].slice(-20),
      ...(expand && collapsed.includes(section) && { collapsedModelSections: collapsed.filter((id) => id !== section) }),
    });
  };
  const reportCallout = ({ kind, line }: Callout, action: "shown" | "opened" | "dismissed") => {
    const [offer] = line.offers;
    workspace.api.captureUiEvent({ name: "model_callout", kind, action, model: offer.model.id, harness: offer.tile.harness.id });
  };
  const showing = callout && menu === null ? callout : undefined;
  const reportShown = useRef(() => {});
  reportShown.current = () => {
    if (!showing || shownCallouts.has(showing.id)) return;
    shownCallouts.add(showing.id);
    reportCallout(showing, "shown");
  };
  useEffect(() => { reportShown.current(); }, [showing?.id]);

  const calloutHover = { onMouseEnter: () => clearTimeout(leaving.current), onMouseLeave: () => { leaving.current = window.setTimeout(dismissCallout, 200); } };

  const openModels = () => {
    setFilter("");
    setMenu("model");
    searchRef.current?.focus();
  };
  const openOnArrowDown = (event: React.KeyboardEvent) => {
    if (event.key !== "ArrowDown") return;
    event.preventDefault();
    dismissCallout();
    openModels();
  };

  const [pointAt, setPointAt] = useState<string>();
  const landOn = () => {
    const key = pointAt ?? released[0]?.key;
    const row = key && searchRef.current?.closest(".model-menu")?.querySelector<HTMLElement>(`[data-row="${CSS.escape(key)}"] [data-nav]`);
    return row || searchRef.current;
  };

  const dismissLatest = useRef(dismissCallout);
  dismissLatest.current = dismissCallout;
  useEffect(() => {
    if (openRequest === handledOpenRequest.current) return;
    handledOpenRequest.current = openRequest;
    if (disabled) return;
    dismissLatest.current();
    openModels();
  }, [openRequest, disabled]);

  const selectedOffer = offerOn(selectedLine, selectedAgent, selectedModel);

  const pick = (harness: Harness, model: string) => {
    if (disabled) return;
    const previous = selectionHarness([harness], value) ? value : null;

    onSelect({
      harness: harness.id,
      profile: harness.profile?.id ?? null,
      model,
      serviceTier: reconcileServiceTier(harness, model, previous?.serviceTier),
      permissionMode: previous ? previous.permissionMode : (harness.options?.defaultPermissionMode ?? null),
      reasoningLevel: reconcileReasoning(
        harness,
        model,
        previous && harness.models.some((entry) => entry.id === model) ? previous.reasoningLevel : null,
      ),
    });

    close();
  };

  const pickLine = (line: PickerLine, agent: PickerAgent, from: PickedFrom) => {
    const offer = (line === selectedLine && agent === selectedAgent && selectedOffer) || defaultOffer(line.offers.filter((offer) => offer.tile === agent));
    if (!offer) return;
    workspace.api.captureUiEvent({
      name: "model_picked",
      section: from,
      model: offer.model.id,
      harness: agent.harness.id,
      new: released.includes(line),
      free: Boolean(offer.model.free),
    });
    pick(agent.harness, offer.model.id);
  };

  const toggleFavorite = (family: string) =>
    mutUpdateUiState.run(workspace, { favoriteModels: favorites.has(family) ? [...favorites].filter((item) => item !== family) : [...favorites, family] });

  const loading = catalogLoading || Boolean(selectedHarness?.catalogPending);
  const fallbackModel = value?.model && (loading || keepsUnlistedModel(selectedHarness))
    ? modelLabel(value.model)
    : null;
  const label = selectedLine
    ? lineName(selectedLine)
    : fallbackModel ?? (loading ? m.model_picker_model() : m.model_picker_choose_model());
  const agentShown = selectedAgent && new Set(selectedLine?.offers.map((offer) => offer.tile)).size > 1 ? selectedAgent : undefined;
  const hint = agentShown ? `${label} — ${agentShown.name}` : label;

  const siblings = selectedLine?.offers.filter((offer) => offer.tile === selectedAgent) ?? [];
  const moveFocus = (event: React.KeyboardEvent<HTMLDivElement>) => {
    if (isImeKey(event.nativeEvent)) return;

    const typed = event.key.length === 1 && event.key !== " " ? filter + event.key : event.key === "Backspace" ? filter.slice(0, -1) : undefined;
    if (typed !== undefined && event.target !== searchRef.current && !event.ctrlKey && !event.metaKey && !event.altKey) {
      event.preventDefault();
      setFilter(typed);
      searchRef.current?.focus();
      return;
    }

    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    const items = Array.from(
      event.currentTarget.querySelectorAll<HTMLElement>("input, .model-menu-list [data-nav]:not([disabled])"),
    );
    if (!items.length) return;

    event.preventDefault();
    const active = document.activeElement?.closest("[data-row]")?.querySelector("[data-nav]") ?? document.activeElement;
    const index = items.findIndex((item) => item === active);
    const list = event.currentTarget.querySelector(".model-menu-list");
    const top = list ? list.getBoundingClientRect().top + parseFloat(getComputedStyle(list).scrollPaddingTop) : 0;
    const shown = active === searchRef.current && event.key === "ArrowDown" ? items.find((item) => item !== active && item.getBoundingClientRect().top >= top) : undefined;
    (shown ?? items[(index + (event.key === "ArrowDown" ? 1 : -1) + items.length) % items.length]).focus();
  };

  return (
    <DirectionProvider direction={document.documentElement.dir === "rtl" ? "rtl" : "ltr"}>
      <div
        className="model-picker relative inline-flex min-w-0 items-center gap-0.5"
        data-onboarding={trigger ? undefined : "model-picker"}
      >
        <Popover.Root
          open={!disabled && menu === "model"}
          onOpenChange={(open) => {
            setFilter("");
            setMenu((current) => (open ? "model" : current === "model" ? null : current));
            if (!open) setPointAt(undefined);
            if (open) dismissCallout();
          }}
        >
          {trigger ? <Popover.Trigger ref={modelTriggerRef} disabled={disabled} render={trigger} onKeyDown={openOnArrowDown} /> : <Tooltip interactive disabled={Boolean(callout)} content={hint} className="min-w-0 max-w-full rounded-md">
            <Popover.Trigger
              ref={modelTriggerRef}
              type="button"
              disabled={disabled}
              className={cn(PILL, "max-w-full", className)}
              aria-label={m.a11y_chat_model({ label: hint })}
              aria-description={callout ? `${lineName(callout.line)}, ${callout.text}` : undefined}
              {...(callout && calloutHover)}
              onKeyDown={openOnArrowDown}
            >
              {agentShown ? (
                <AgentIconTile icon={agentShown.icon} brand={agentShown.brand} size="xs" />
              ) : selectedAgent ? null : value?.harness ? (
                <HarnessLogo harness={value.harness} logo={selectedHarness?.logo} size={14} />
              ) : null}
              {selectedOffer && <ModelMark model={selectedOffer.model} harness={selectedOffer.tile.harness.id} size={14} />}
              <span className="model-picker-label min-w-0 overflow-hidden text-ellipsis whitespace-nowrap">
                {label}
              </span>
              <ChevronDown size={14} className="shrink-0 text-muted" />
            </Popover.Trigger>
          </Tooltip>}
          <Popover.Portal container={portalContainer}>
            <Popover.Positioner
              className="z-70"
              side="top"
              align="end"
              sideOffset={8}
              collisionPadding={8}
              collisionAvoidance={{ fallbackAxisSide: "none" }}
              positionMethod="fixed"
            >
              <Popover.Popup
                initialFocus={landOn}
                onKeyDown={moveFocus}
                aria-label={m.model_picker_model()}
                className="model-menu group/picker flex flex-col overflow-hidden rounded-lg border border-border bg-background shadow-dropdown outline-none"
                style={{
                  width: "min(440px, calc(100vw - 16px))",
                  maxHeight: "min(340px, var(--available-height))",
                }}
              >
                <div className="flex shrink-0 items-center border-b border-border-variant pe-1.5">
                  <input
                    ref={searchRef}
                    type="text"
                    aria-label={m.model_picker_search_models()}
                    placeholder={m.model_picker_search_models()}
                    value={filter}
                    onChange={(event) => setFilter(event.target.value)}
                    onKeyDown={(event) => {
                      if (event.key !== "Enter" || isImeKey(event.nativeEvent) || !filter.trim()) return;
                      event.preventDefault();
                      event.currentTarget.closest(".model-menu")?.querySelector<HTMLElement>("[data-row] [data-nav]")?.click();
                    }}
                    className="min-w-0 flex-1 border-0 bg-transparent px-3 py-2 text-sm outline-none"
                  />
                  <IconButton
                    type="button"
                    size="small"
                    aria-label={m.settings_page_harnesses()}
                    onClick={() => {
                      close();
                      onOpenSettings();
                    }}
                  >
                    <Settings size={16} aria-hidden="true" />
                  </IconButton>
                </div>
                <ModelList
                  lines={lines}
                  agents={agents}
                  filter={filter}
                  onClearFilter={() => setFilter("")}
                  favorites={favorites}
                  released={released}
                  pointedAt={pointAt}
                  featured={feed?.featured.map(({ model }) => model) ?? EMPTY_IDS}
                  order={uiState?.modelSectionOrder ?? EMPTY_IDS}
                  collapsed={uiState?.collapsedModelSections ?? EMPTY_IDS}
                  onCollapse={(collapsedModelSections) => mutUpdateUiState.run(workspace, { collapsedModelSections })}
                  selectedLine={selectedLine}
                  selectedAgent={selectedAgent}
                  onPick={pickLine}
                  onToggleFavorite={toggleFavorite}
                >
                  {harnesses.length === 0 && (
                    <div className={MODEL_MORE_CLASS_NAME}>{m.model_picker_detecting_harnesses()}</div>
                  )}
                  {signedOut.map(({ h, name, open }) => {
                    const mark = harnessMark(h);
                    return (
                      <div key={harnessKey(h)} className="flex items-center gap-2 px-2 py-1.5 text-sm">
                        <AgentIconTile icon={mark.icon} brand={mark.brand} size="xs" />
                        <span className="min-w-0 flex-1 truncate">
                          {name}
                          <span className="text-muted"> · {m.settings_page_not_signed_in()}</span>
                        </span>
                        <Button type="button" size="small" data-nav onClick={() => { close(); open(); }}>
                          {m.harness_setup_login()}
                        </Button>
                      </div>
                    );
                  })}
                </ModelList>
              </Popover.Popup>
            </Popover.Positioner>
          </Popover.Portal>
        </Popover.Root>
        <ModelCallout
          callout={callout}
          open={Boolean(callout) && menu === null}
          anchor={modelTriggerRef}
          hover={calloutHover}
          onDismiss={dismissCallout}
          onOpen={() => {
            if (callout) setPointAt(callout.line.key);
            dismissCallout(true);
            openModels();
          }}
        />
        <EffortMenu
          value={value}
          onSelect={onSelect}
          selectedHarness={selectedHarness}
          selectedOffer={selectedOffer}
          siblings={siblings}
          reasoningChoices={reasoningChoices}
          defaultReasoningId={defaultReasoningId}
          onSelectReasoning={onSelectReasoning}
          nativeOptions={nativeOptions}
          onSelectNativeOption={onSelectNativeOption}
          disabled={disabled}
          open={!disabled && menu === "effort"}
          onOpenChange={(open) => setMenu((current) => (open ? "effort" : current === "effort" ? null : current))}
        />
        <PermissionMenu
          value={value}
          permissionChoices={permissionChoices}
          defaultPermissionId={defaultPermissionId}
          onSelectPermission={onSelectPermission}
          disabled={disabled}
          open={!disabled && menu === "permissions"}
          onOpenChange={(open) => setMenu((current) => (open ? "permissions" : current === "permissions" ? null : current))}
        />
      </div>
      <EscapeScope enabled={menu !== null} onEscape={close} />
    </DirectionProvider>
  );
}

const EMPTY_HARNESSES: Harness[] = [];
const EMPTY_PROVIDERS: OpenCodeProvider[] = [];
const EMPTY_ENDPOINTS: LocalModelConnection[] = [];
const EMPTY_IDS: string[] = [];

const calledOut = new WeakSet<object>();
const shownCallouts = new Set<string>();

const NO_RELEASES: Record<string, string> = {};
