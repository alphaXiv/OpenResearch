import { useContext, useState } from "react";
import { Menu } from "@base-ui/react/menu";
import { Brain, Check, ChevronDown, ChevronRight, Minus, Rocket, Ruler, Settings, Turtle, Workflow, Zap, type LucideIcon } from "lucide-react";
import {
  reconcileReasoning,
  reconcileServiceTier,
  REASONING_DEFAULT_ID,
  SERVICE_TIER_DEFAULT_ID,
  serviceTiersFor,
  type AgentSelection,
  type Harness,
  type ModelVariant,
  type OptionChoice,
} from "@/api/api";
import { m } from "@/paraglide/messages.js";
import type { NativeOption } from "@/utils/chat/acp";
import { VARIANT_EFFORTS, variantOffer, type ModelOffer } from "@/utils/chat/modelLines";
import { MENU_LABEL, MENU_POPUP, MENU_SEPARATOR, SwitchIndicator, Tooltip } from "@/components/ui";
import { cn } from "@/components/ui/cn";
import { EscapeScope } from "@/components/ui/EscapeScope";
import { WorkspaceDomContext } from "@/components/ui/WorkspaceDom";
import type { PickerAgent } from "./pickerAgents";
import { PILL, SETTINGS_ROW } from "./pickerStyles";

const EFFORT_DOTS: Partial<Record<string, { dots: number[]; tone: string }>> = {
  minimal: { dots: [4], tone: "text-muted" },
  low: { dots: [4], tone: "text-accent-green" },
  medium: { dots: [3, 4, 5], tone: "text-accent-amber" },
  high: { dots: [1, 3, 4, 5, 7], tone: "text-accent-orange" },
  xhigh: { dots: [0, 2, 4, 6, 8], tone: "text-accent-red" },
  max: { dots: [0, 1, 2, 3, 4, 5, 6, 7, 8], tone: "text-accent-purple" },
};

const ULTRACODE = "ultracode";

function EffortIcon({ id }: { id: string | null | undefined }) {
  if (id === ULTRACODE) return <Workflow size={14} aria-hidden="true" className="shrink-0 text-accent-purple" />;

  const effort = (id && EFFORT_DOTS[id]) || (id?.startsWith("ultra") ? EFFORT_DOTS.max : null);
  return (
    <svg viewBox="0 0 14 14" className="size-3.5 shrink-0" aria-hidden="true">
      {Array.from({ length: 9 }, (_, dot) => (
        <rect
          key={dot}
          x={(dot % 3) * 5}
          y={Math.floor(dot / 3) * 5}
          width="4"
          height="4"
          rx="1"
          fill="currentColor"
          className={effort?.dots.includes(dot) ? effort.tone : "text-border"}
        />
      ))}
    </svg>
  );
}

const SPEEDS = ["flex", null, "fast", "ultrafast"] as const;
const SPEED_ICONS: Record<string, LucideIcon> = { flex: Turtle, fast: Zap, ultrafast: Rocket };

function speedName(speed: string | null) {
  return speed === "fast" ? m.model_picker_speed_fast()
    : speed === "ultrafast" ? m.model_picker_speed_ultrafast()
      : speed === "flex" ? m.model_picker_speed_flex()
        : speed ?? m.service_tier_standard();
}

function SpeedIcon({ speed }: { speed: string | null }) {
  const Icon = speed ? SPEED_ICONS[speed] ?? Zap : Minus;
  return <Icon size={14} aria-hidden="true" className={cn("shrink-0", speed && "text-accent-amber")} />;
}

const SPEED_SEGMENT =
  "inline-flex h-6 w-7 cursor-default items-center justify-center rounded-sm text-subtext outline-none transition-[background,color] duration-120 ease-standard data-[highlighted]:text-text data-[checked]:bg-background data-[checked]:text-text data-[checked]:shadow-segment focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus";

function SettingsSubmenu({
  label,
  detail,
  choices,
  value,
  defaultId,
  onSelect,
}: {
  label: string;
  detail?: string;
  choices: OptionChoice[];
  value?: string | null;
  defaultId?: string | null;
  onSelect: (id: string) => void;
}) {
  const { portalContainer } = useContext(WorkspaceDomContext);

  const [open, setOpen] = useState(false);

  return (
    <Menu.SubmenuRoot open={open} onOpenChange={setOpen}>
      <Menu.SubmenuTrigger delay={0} label={label} className={SETTINGS_ROW}>
        <span>{label}</span>
        <span className="ms-auto max-w-36 truncate text-muted">{detail}</span>
        <ChevronRight size={14} aria-hidden="true" className="shrink-0 text-muted rtl:rotate-180" />
      </Menu.SubmenuTrigger>
      <Menu.Portal container={portalContainer}>
        <Menu.Positioner className="z-70" alignOffset={-6} collisionPadding={8} positionMethod="fixed">
          <Menu.Popup
            aria-label={label}
            className="overflow-y-auto rounded-lg border border-border bg-background p-1.5 shadow-dropdown outline-none"
            style={{
              width: "min(320px, calc(100vw - 16px))",
              maxHeight: "min(360px, var(--available-height))",
            }}
          >
            <Menu.RadioGroup
              value={value}
              onValueChange={(id) => {
                if (typeof id === "string") onSelect(id);
              }}
            >
              {choices.map((choice) => (
                <Menu.RadioItem
                  key={choice.id}
                  value={choice.id}
                  closeOnClick
                  label={choice.label}
                  className={cn(SETTINGS_ROW, "items-start")}
                >
                  <span className="flex min-w-0 flex-col items-start gap-0.5">
                    <span>
                      {choice.label}
                      {choice.id === defaultId && (
                        <span className="text-muted"> {m.model_picker_default()}</span>
                      )}
                    </span>
                    {choice.description && (
                      <span className="text-sm font-normal leading-snug text-muted">
                        {choice.description}
                      </span>
                    )}
                  </span>
                  <Menu.RadioItemIndicator className="shrink-0">
                    <Check size={14} aria-hidden="true" />
                  </Menu.RadioItemIndicator>
                </Menu.RadioItem>
              ))}
            </Menu.RadioGroup>
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
      <EscapeScope enabled={open} onEscape={() => setOpen(false)} />
    </Menu.SubmenuRoot>
  );
}

export function EffortMenu({
  value,
  onSelect,
  selectedHarness,
  selectedOffer,
  siblings,
  reasoningChoices,
  defaultReasoningId,
  onSelectReasoning,
  nativeOptions,
  onSelectNativeOption,
  disabled,
  open,
  onOpenChange,
}: {
  value: AgentSelection | null;
  onSelect: (value: AgentSelection) => void;
  selectedHarness?: Harness;
  selectedOffer?: ModelOffer<PickerAgent>;
  siblings: ModelOffer<PickerAgent>[];
  reasoningChoices: OptionChoice[];
  defaultReasoningId?: string | null;
  onSelectReasoning?: (id: string) => void;
  nativeOptions: NativeOption[];
  onSelectNativeOption?: (optionId: string, value: string) => void;
  disabled: boolean;
  open: boolean;
  onOpenChange: (open: boolean) => void;
}) {
  const { portalContainer } = useContext(WorkspaceDomContext);

  const variant = selectedOffer?.model.parsed.variant;
  const varies = (field: keyof ModelVariant) => new Set(siblings.map((offer) => offer.model.parsed.variant[field])).size > 1;
  const variantEfforts = varies("effort")
    ? [...new Set(siblings.map((offer) => offer.model.parsed.variant.effort))].sort((a, b) => effortRank(a) - effortRank(b))
    : [];
  const variantContext = varies("context") ? siblings.find((offer) => offer.model.parsed.variant.context)?.model.parsed.variant.context : undefined;
  const pickVariant = (change: Partial<ModelVariant>) => {
    const offer = variant && variantOffer(siblings, variant, change);
    if (!offer || !value || !selectedHarness) return;
    onSelect({ ...value, model: offer.model.id, reasoningLevel: reconcileReasoning(selectedHarness, offer.model.id, value.reasoningLevel) });
  };
  const variantSpeeds = varies("speed") ? SPEEDS.filter((speed) => siblings.some((offer) => offer.model.parsed.variant.speed === speed)) : [];
  const variantSwitches = Boolean(variant && (variantSpeeds.length || varies("thinking") || variantContext));
  const hasVariants = Boolean(variant && (variantEfforts.length || variantSwitches));

  const effectiveReasoningId = value?.reasoningLevel ?? defaultReasoningId ?? reasoningChoices[0]?.id;
  const reasoningLabel = reasoningChoices.find((choice) => choice.id === effectiveReasoningId)?.label;
  const ultracodeChoice = reasoningChoices.find((choice) => choice.id === ULTRACODE);
  const effortChoices = reasoningChoices.filter((choice) => choice.id !== ULTRACODE);
  const ultracode = effectiveReasoningId === ULTRACODE;
  const effectiveServiceTier = reconcileServiceTier(selectedHarness, value?.model, value?.serviceTier);
  const fastChoice = serviceTiersFor(selectedHarness, value?.model).find((choice) => choice.id === "priority");
  const effortLabel = variant && variantEfforts.length ? effortName(variant.effort) : reasoningLabel;
  const speeds: (string | null)[] = variantSpeeds.length ? variantSpeeds : fastChoice ? [null, "fast"] : [];
  const speed = variant?.speed ?? (fastChoice?.id === effectiveServiceTier ? "fast" : null);
  const pickSpeed = (next: string | null) => {
    if (variantSpeeds.length) pickVariant({ speed: next });
    else if (value && fastChoice) onSelect({ ...value, serviceTier: next ? fastChoice.id : SERVICE_TIER_DEFAULT_ID });
  };
  const switchTier = speeds.length === 2 && speeds.includes(null) ? speeds.find((tier) => tier !== null) : undefined;
  const speedLabel = (tier: string) => (tier === "fast" ? m.model_picker_fast_mode() : speedName(tier));

  if (!(reasoningChoices.length > 0 || nativeOptions.length > 0 || fastChoice || hasVariants)) return null;
  return (
    <Menu.Root
      open={open}
      modal={false}
      onOpenChange={onOpenChange}
    >
      <Tooltip interactive content={m.model_picker_effort_options()} className="rounded-md">
        <Menu.Trigger
          disabled={disabled}
          className={PILL}
          aria-label={[
            effortLabel ? `${m.model_picker_effort()}: ${effortLabel}` : m.model_picker_effort(),
            speed ? speedLabel(speed) : null,
          ].filter(Boolean).join(" · ")}
        >
          {speed && <SpeedIcon speed={speed} />}
          {effortLabel ? (
            <>
              <EffortIcon id={variantEfforts.length ? variant?.effort : effectiveReasoningId} />
              <span>{effortLabel}</span>
            </>
          ) : (
            <Settings size={14} aria-hidden="true" />
          )}
          <ChevronDown size={14} className="shrink-0 text-muted" />
        </Menu.Trigger>
      </Tooltip>
      <Menu.Portal container={portalContainer}>
        <Menu.Positioner className="z-70" side="top" align="end" sideOffset={8} collisionPadding={8} positionMethod="fixed">
          <Menu.Popup aria-label={m.model_picker_effort_options()} className={MENU_POPUP} style={{ width: "min(240px, calc(100vw - 16px))", maxHeight: "min(400px, var(--available-height))" }}>
            {effortChoices.length > 0 && (
              <Menu.Group>
                <Menu.GroupLabel className={MENU_LABEL}>{m.model_picker_effort()}</Menu.GroupLabel>
                <Menu.RadioGroup
                  value={ultracode ? "xhigh" : effectiveReasoningId}
                  onValueChange={(id) => {
                    if (typeof id === "string") onSelectReasoning?.(id);
                  }}
                >
                  {effortChoices.map((choice) => (
                    <Menu.RadioItem key={choice.id} value={choice.id} closeOnClick label={choice.label} className={SETTINGS_ROW}>
                      <span className="inline-flex items-center gap-2">
                        <EffortIcon id={choice.id} />
                        {choice.label}
                        {choice.id === defaultReasoningId && choice.id !== REASONING_DEFAULT_ID && <span className="text-muted">{m.model_picker_default()}</span>}
                      </span>
                      <Menu.RadioItemIndicator>
                        <Check size={14} />
                      </Menu.RadioItemIndicator>
                    </Menu.RadioItem>
                  ))}
                </Menu.RadioGroup>
              </Menu.Group>
            )}
            {variant && variantEfforts.length > 0 && (
              <Menu.Group>
                <Menu.GroupLabel className={MENU_LABEL}>{m.model_picker_effort()}</Menu.GroupLabel>
                <Menu.RadioGroup
                  value={variant.effort ?? ""}
                  onValueChange={(id) => {
                    if (typeof id === "string") pickVariant({ effort: id || null });
                  }}
                >
                  {variantEfforts.map((effort) => (
                    <Menu.RadioItem key={effort ?? ""} value={effort ?? ""} closeOnClick label={effortName(effort)} className={SETTINGS_ROW}>
                      <span className="inline-flex items-center gap-2">
                        <EffortIcon id={effort} />
                        {effortName(effort)}
                      </span>
                      <Menu.RadioItemIndicator>
                        <Check size={14} />
                      </Menu.RadioItemIndicator>
                    </Menu.RadioItem>
                  ))}
                </Menu.RadioGroup>
              </Menu.Group>
            )}
            {nativeOptions.map((option) => (
              <SettingsSubmenu
                key={option.id}
                label={option.name}
                detail={option.choices.find((choice) => choice.id === option.currentValue)?.label}
                choices={option.choices}
                value={option.currentValue}
                onSelect={(id) => onSelectNativeOption?.(option.id, id)}
              />
            ))}
            {(ultracodeChoice || speeds.length > 0 || variantSwitches) && (effortChoices.length > 0 || variantEfforts.length > 0 || nativeOptions.length > 0) && (
              <Menu.Separator className={MENU_SEPARATOR} />
            )}
            {ultracodeChoice && (
              <Tooltip interactive side="start" content={m.model_picker_ultracode_description()} className="flex w-full rounded-sm">
                <Menu.CheckboxItem
                  className={SETTINGS_ROW}
                  checked={ultracode}
                  onCheckedChange={(checked) => onSelectReasoning?.(checked ? ULTRACODE : "xhigh")}
                >
                  <span className="inline-flex items-center gap-2">
                    <EffortIcon id={ULTRACODE} />
                    {ultracodeChoice.label}
                  </span>
                  <SwitchIndicator checked={ultracode} aria-hidden="true" />
                </Menu.CheckboxItem>
              </Tooltip>
            )}
            {switchTier && (
              <Menu.CheckboxItem className={SETTINGS_ROW} checked={speed === switchTier} onCheckedChange={(checked) => pickSpeed(checked ? switchTier : null)}>
                <span className="inline-flex items-center gap-2">
                  <SpeedIcon speed={switchTier} />
                  {speedLabel(switchTier)}
                </span>
                <SwitchIndicator checked={speed === switchTier} aria-hidden="true" />
              </Menu.CheckboxItem>
            )}
            {speeds.length > 1 && !switchTier && (
              <Menu.Group className="flex min-h-8 items-center justify-between gap-3 px-2 py-1">
                <Menu.GroupLabel className="inline-flex min-w-0 items-baseline gap-2 text-sm text-text">
                  {m.model_picker_speed()}
                  <span className="truncate text-muted">{speedName(speed)}</span>
                </Menu.GroupLabel>
                <Menu.RadioGroup
                  value={speed ?? ""}
                  onValueChange={(next) => { if (typeof next === "string") pickSpeed(next || null); }}
                  className="inline-flex shrink-0 items-center gap-0.5 rounded-md bg-hover-subtle p-0.5"
                >
                  {speeds.map((tier) => (
                    <Tooltip key={tier ?? ""} interactive content={speedName(tier)} className="flex rounded-sm">
                      <Menu.RadioItem value={tier ?? ""} closeOnClick={false} label={speedName(tier)} aria-label={speedName(tier)} className={SPEED_SEGMENT}>
                        <SpeedIcon speed={tier} />
                      </Menu.RadioItem>
                    </Tooltip>
                  ))}
                </Menu.RadioGroup>
              </Menu.Group>
            )}
            {variant && varies("thinking") && (
              <Menu.CheckboxItem className={SETTINGS_ROW} checked={variant.thinking} onCheckedChange={(checked) => pickVariant({ thinking: checked })}>
                <span className="inline-flex items-center gap-2">
                  <Brain size={14} aria-hidden="true" className="text-accent-purple" />
                  {m.model_picker_thinking()}
                </span>
                <SwitchIndicator checked={variant.thinking} aria-hidden="true" />
              </Menu.CheckboxItem>
            )}
            {variant && variantContext && (
              <Menu.CheckboxItem className={SETTINGS_ROW} checked={variant.context !== null} onCheckedChange={(checked) => pickVariant({ context: checked ? variantContext : null })}>
                <span className="inline-flex items-center gap-2">
                  <Ruler size={14} aria-hidden="true" className="text-accent-teal" />
                  {m.model_picker_context_size({ size: variantContext.toUpperCase() })}
                </span>
                <SwitchIndicator checked={variant.context !== null} aria-hidden="true" />
              </Menu.CheckboxItem>
            )}
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  );
}

const effortRank = (effort: string | null) => VARIANT_EFFORTS.findIndex((known) => known === effort);

const EFFORT_NAMES: Partial<Record<string, () => string>> = {
  none: m.model_picker_effort_none,
  minimal: m.model_picker_effort_minimal,
  low: m.model_picker_effort_low,
  medium: m.model_picker_effort_medium,
  high: m.model_picker_effort_high,
  xhigh: m.model_picker_effort_xhigh,
  max: m.model_picker_effort_max,
};

function effortName(effort: string | null) {
  return effort ? (EFFORT_NAMES[effort]?.() ?? effort) : m.model_picker_effort_default();
}
