import { useContext, type ReactNode } from "react";
import { Menu } from "@base-ui/react/menu";
import { Check, ChevronDown, ListChecks, Lock, LockOpen, Pencil, ShieldCheck, type LucideIcon } from "lucide-react";
import type { AgentSelection, OptionChoice } from "@/api/api";
import { m } from "@/paraglide/messages.js";
import { MENU_LABEL, MENU_POPUP, Tooltip } from "@/components/ui";
import { cn } from "@/components/ui/cn";
import { WorkspaceDomContext } from "@/components/ui/WorkspaceDom";
import { PILL, SETTINGS_ROW } from "./pickerStyles";

const PERMISSION_ICONS: Record<string, { icon: LucideIcon; tone: string }> = {
  ask: { icon: Lock, tone: "text-accent-amber" },
  manual: { icon: Lock, tone: "text-accent-amber" },
  default: { icon: Lock, tone: "text-accent-amber" },
  "accept-edits": { icon: Pencil, tone: "text-accent-orange" },
  acceptEdits: { icon: Pencil, tone: "text-accent-orange" },
  plan: { icon: ListChecks, tone: "text-accent-teal" },
  auto: { icon: ShieldCheck, tone: "text-accent-blue" },
  "approve-for-me": { icon: ShieldCheck, tone: "text-accent-blue" },
  "auto-approve": { icon: LockOpen, tone: "text-accent-red" },
  bypass: { icon: LockOpen, tone: "text-accent-red" },
  bypassPermissions: { icon: LockOpen, tone: "text-accent-red" },
  "full-access": { icon: LockOpen, tone: "text-accent-red" },
};

function PermissionIcon({ id }: { id: string | null | undefined }) {
  const permission = id ? PERMISSION_ICONS[id] : undefined;
  const Icon = permission?.icon ?? ShieldCheck;
  return <Icon size={14} aria-hidden="true" className={cn("shrink-0", permission?.tone ?? "text-subtext")} />;
}

function DescribedRadioItem({ choice, icon, isDefault }: { choice: OptionChoice; icon?: ReactNode; isDefault: boolean }) {
  return (
    <Menu.RadioItem value={choice.id} closeOnClick label={choice.label} className={cn(SETTINGS_ROW, "items-start")}>
      <span className="flex min-w-0 items-start gap-2">
        {icon && <span className="flex h-5 items-center">{icon}</span>}
        <span className="flex min-w-0 flex-col items-start gap-0.5">
          <span>
            {choice.label}
            {isDefault && <span className="text-muted"> {m.model_picker_default()}</span>}
          </span>
          {choice.description && <span className="text-sm leading-snug text-muted">{choice.description}</span>}
        </span>
      </span>
      <Menu.RadioItemIndicator className="flex h-5 shrink-0 items-center">
        <Check size={14} aria-hidden="true" />
      </Menu.RadioItemIndicator>
    </Menu.RadioItem>
  );
}

export function PermissionMenu({
  value,
  permissionChoices,
  defaultPermissionId,
  onSelectPermission,
  disabled,
  open,
  onOpenChange,
}: {
  value: AgentSelection | null;
  permissionChoices: OptionChoice[];
  defaultPermissionId?: string | null;
  onSelectPermission?: (id: string) => void;
  disabled: boolean;
  open: boolean;
  onOpenChange: (open: boolean) => void;
}) {
  const { portalContainer } = useContext(WorkspaceDomContext);

  const effectivePermissionId = value?.permissionMode ?? defaultPermissionId ?? permissionChoices[0]?.id;
  const permissionLabel = permissionChoices.find((choice) => choice.id === effectivePermissionId)?.label;
  const permissionSummary = permissionLabel ? `${m.model_picker_permissions()}: ${permissionLabel}` : m.model_picker_permissions();

  if (permissionChoices.length === 0) return null;
  return (
    <Menu.Root
      open={open}
      modal={false}
      onOpenChange={onOpenChange}
    >
      <Tooltip interactive content={permissionSummary} className="rounded-md">
        <Menu.Trigger disabled={disabled} className={PILL} aria-label={permissionSummary}>
          <PermissionIcon id={effectivePermissionId} />
          <ChevronDown size={14} className="shrink-0 text-muted" />
        </Menu.Trigger>
      </Tooltip>
      <Menu.Portal container={portalContainer}>
        <Menu.Positioner className="z-70" side="top" align="end" sideOffset={8} collisionPadding={8} positionMethod="fixed">
          <Menu.Popup
            aria-label={m.model_picker_permissions()}
            className={MENU_POPUP}
            style={{ width: "min(320px, calc(100vw - 16px))", maxHeight: "min(560px, var(--available-height))" }}
          >
            <Menu.Group>
              <Menu.GroupLabel className={MENU_LABEL}>{m.model_picker_permissions()}</Menu.GroupLabel>
              <Menu.RadioGroup
                value={effectivePermissionId}
                onValueChange={(id) => {
                  if (typeof id === "string") onSelectPermission?.(id);
                }}
              >
                {permissionChoices.map((choice) => (
                  <DescribedRadioItem key={choice.id} choice={choice} icon={<PermissionIcon id={choice.id} />} isDefault={choice.id === defaultPermissionId} />
                ))}
              </Menu.RadioGroup>
            </Menu.Group>
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  );
}
