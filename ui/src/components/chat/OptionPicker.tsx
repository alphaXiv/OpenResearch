import { useEffect, useId, useLayoutEffect, useRef, useState, type ButtonHTMLAttributes, type ReactNode } from "react";
import { Check, ChevronDown, Plus } from "lucide-react";
import { REASONING_DEFAULT_ID, type OptionChoice } from "@/api/api";
import { m } from "@/paraglide/messages.js";
import { usePopover } from "@/hooks/usePopover";
import { EscapeScope } from "@/components/ui/EscapeScope";
import { IconButton, MenuItem } from "@/components/ui";
import { cn } from "@/components/ui/cn";

const MODEL_GROUP_CLASS_NAME = [
  "model-group flex items-center justify-between gap-2",
  "text-sm font-medium text-text pt-2.5 px-2 pb-1.5",
].join(" ");

export function OptionPicker({
  triggerIcon,
  triggerLabel,
  onTriggerClick,
  menuAction,
  choices,
  value,
  defaultId,
  placeholder,
  ariaLabelledBy,
  header,
  align = "left",
  dropDown = false,
  disabled = false,
  variant = "pill",
  title,
  numbered = false,
  searchPlaceholder,
  renderIcon,
  renderLabel,
  floating = false,
  openOnHover = false,
  onSelect,
  className,
}: {
  triggerIcon?: ReactNode;
  triggerLabel?: string;
  onTriggerClick?: () => void;
  menuAction?: { label: string; onSelect: () => void };
  choices: OptionChoice[];
  value: string | null;
  defaultId?: string | null;
  placeholder?: string;
  ariaLabelledBy?: string;
  header?: string;
  align?: "left" | "right";
  dropDown?: boolean;
  disabled?: boolean;
  variant?: "pill" | "bare" | "field";
  title?: string;
  numbered?: boolean;
  searchPlaceholder?: string;
  renderIcon?: (choice: OptionChoice) => ReactNode;
  renderLabel?: (choice: OptionChoice) => ReactNode;
  floating?: boolean;
  openOnHover?: boolean;
  onSelect: (id: string) => void;
  className?: string;
}) {
  const buttonRef = useRef<HTMLButtonElement>(null);
  const valueId = useId();
  const { open, setOpen, ref } = usePopover(buttonRef);
  const menuRef = useRef<HTMLDivElement>(null);
  const [filter, setFilter] = useState("");
  const openedByHover = useRef(false);
  const touchTrigger = useRef(false);
  const closeTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  useEffect(() => () => clearTimeout(closeTimer.current), []);
  useLayoutEffect(() => {
    const menu = menuRef.current;
    const anchor = ref.current;
    if (!open || !floating || !menu || !anchor) return undefined;
    if (!menu.matches(":popover-open")) {
      menu.showPopover();
      menu.querySelector("input")?.focus();
    }
    const position = () => {
      const bounds = anchor.getBoundingClientRect();
      const below = window.innerHeight - bounds.bottom - 12;
      const above = bounds.top - 12;
      const needed = Math.min(380, menu.scrollHeight);
      const downward = dropDown ? below >= needed || below >= above : above < needed && below > above;
      menu.style.width = `${bounds.width}px`;
      menu.style.minWidth = "0";
      menu.style.maxHeight = `${Math.max(0, Math.min(380, downward ? below : above))}px`;
      menu.style.left = `${bounds.left}px`;
      menu.style.top = `${downward ? bounds.bottom + 4 : bounds.top - menu.getBoundingClientRect().height - 4}px`;
    };
    position();
    window.addEventListener("resize", position);
    window.addEventListener("scroll", position, true);
    return () => {
      window.removeEventListener("resize", position);
      window.removeEventListener("scroll", position, true);
    };
  }, [open, floating, dropDown, filter, choices.length, ref]);
  if (choices.length === 0 && !menuAction) return null;

  const effectiveId = value ?? defaultId ?? (placeholder !== undefined ? null : choices[0]?.id ?? null);
  const current = choices.find((c) => c.id === effectiveId);
  const defaultChoice = choices.find((c) => c.id === defaultId);
  const pinned =
    variant === "bare" && defaultChoice?.id === REASONING_DEFAULT_ID
      ? defaultChoice
      : undefined;
  const rest = pinned ? choices.filter((c) => c.id !== pinned.id) : choices;
  const visible = rest.filter((c) => `${c.label} ${c.id}`.toLowerCase().includes(filter.toLowerCase()));
  const label = current?.label ?? placeholder ?? choices.at(0)?.label ?? "";

  const activateTrigger = () => {
    openedByHover.current = false;
    setFilter("");
    if (onTriggerClick && !touchTrigger.current) {
      setOpen(false);
      onTriggerClick();
    } else {
      setOpen((value) => !value);
    }
  };

  const choose = (id: string) => {
    onSelect(id);
    setOpen(false);
    buttonRef.current?.focus();
  };

  const iconTriggerProps: Omit<ButtonHTMLAttributes<HTMLButtonElement>, "title"> = {
    "aria-label": triggerLabel ?? title ?? header ?? label,
    "aria-haspopup": "menu",
    "aria-expanded": open,
    disabled,
    onPointerDown: (event) => { touchTrigger.current = event.pointerType === "touch"; },
    onClick: activateTrigger,
    onKeyDown: (event) => {
      touchTrigger.current = false;
      if (!onTriggerClick || event.key !== "ArrowDown") return;
      event.preventDefault();
      openedByHover.current = false;
      setFilter("");
      setOpen(true);
      menuRef.current?.querySelector("input")?.focus();
    },
  };

  return (
    <div className={`option-picker relative inline-flex${variant === "field" || triggerLabel ? " w-full" : ""}`} ref={ref}
      onPointerEnter={(event) => {
        if (!openOnHover || disabled || event.pointerType !== "mouse") return;
        clearTimeout(closeTimer.current);
        if (!open) {
          openedByHover.current = true;
          setFilter("");
          setOpen(true);
        }
      }}
      onPointerLeave={() => {
        if (!openOnHover) return;
        closeTimer.current = setTimeout(() => {
          if (!menuRef.current?.contains(document.activeElement)) setOpen(false);
        }, 150);
      }}
    >
      {triggerIcon ? (
        triggerLabel ? (
          <MenuItem {...iconTriggerProps} ref={buttonRef} active={open} className={cn("min-h-7 py-1", className)}>
            <span className="flex items-center gap-4">{triggerIcon}{triggerLabel}</span>
          </MenuItem>
        ) : (
          <IconButton {...iconTriggerProps} ref={buttonRef} size="small" active={open} className={className}>
            {triggerIcon}
          </IconButton>
        )
      ) : (
      <button
        ref={buttonRef}
        type="button"
        className={cn(
          variant === "field"
            ? "inline-flex h-9 w-full items-center justify-between gap-2 rounded-md border border-border bg-background px-3 text-sm font-normal text-text transition-colors duration-120 ease-standard hover:bg-surface disabled:opacity-45"
            : `inline-flex h-8 items-center rounded-md transition-[background,color] duration-150 ease-standard hover:bg-surface ${variant === "pill" ? "composer-pill gap-1 px-2 text-sm text-text whitespace-nowrap" : "composer-bare gap-1 px-1 text-sm text-text"}`,
          className,
        )}
        title={title}
        aria-labelledby={ariaLabelledBy ? `${ariaLabelledBy} ${valueId}` : undefined}
        aria-haspopup="menu"
        aria-expanded={open}
        disabled={disabled}
        onClick={activateTrigger}
      >
        <span className="inline-flex min-w-0 items-center gap-2">
          {current && renderIcon?.(current)}
          <span id={ariaLabelledBy ? valueId : undefined} className={cn("truncate", !current && placeholder && "text-muted")}>
            {current ? renderLabel?.(current) ?? label : label}
          </span>
        </span>
        <ChevronDown size={12} />
      </button>
      )}
      {open && (
        <div ref={menuRef} popover={floating ? "manual" : undefined}
          style={floating ? { position: "fixed", inset: "auto", margin: 0 } : undefined}
          className={`option-menu absolute bottom-[calc(100%_+_8px)] start-0 max-h-95 flex flex-col bg-background border border-border rounded-lg shadow-menu z-50 overflow-hidden min-w-47.5 p-1.5 [&.align-right]:start-auto [&.align-right]:end-0 [&.drop-down]:bottom-auto [&.drop-down]:top-[calc(100%_+_4px)] [&.session-menu]:start-auto [&.session-menu]:end-1.5 [&.session-menu]:top-[calc(100%_-_2px)] [&.session-menu]:min-w-35 ${choices.some((choice) => choice.description) ? "min-w-80" : ""} ${variant === "field" ? "min-w-full text-text" : ""} ${align === "right" ? "align-right" : ""} ${dropDown ? "drop-down" : ""}`}>
          {header && <div className={MODEL_GROUP_CLASS_NAME}>{header}</div>}
          {menuAction && <MenuItem type="button" onClick={() => {
            setOpen(false);
            buttonRef.current?.focus();
            menuAction.onSelect();
          }}><span className="flex items-center gap-2"><Plus size={14} />{menuAction.label}</span></MenuItem>}
          {searchPlaceholder && <input autoFocus={!openedByHover.current} aria-label={searchPlaceholder} placeholder={searchPlaceholder} value={filter} onChange={(e) => setFilter(e.target.value)} className={cn("mb-2 shrink-0 border-b border-border bg-background px-2 py-2 text-sm outline-none", menuAction && "mt-1.5")} />}
          <div className="min-h-0 overflow-y-auto">
          {pinned && (
            <>
              <MenuItem type="button" onClick={() => choose(pinned.id)}>
                <span className="inline-flex items-center gap-2">
                  {renderIcon?.(pinned)}
                  <span>
                    {renderLabel?.(pinned) ?? pinned.label}
                    {/* An unnamed sentinel's label already IS "Default", so the
                        usual marker would read "Default · Default" — say where
                        the behavior comes from instead. A named one ("Adaptive")
                        gets the standard marker. */}
                    <span className="option-default text-muted font-normal">
                      {m.model_picker_cli_configuration()}
                    </span>
                  </span>
                </span>
                {effectiveId === pinned.id && <Check size={14} />}
              </MenuItem>
              <div className="option-sep h-px m-1 bg-border-variant" />
            </>
          )}
          {visible.map((c, i) => (
            <MenuItem type="button" key={c.id} onClick={() => choose(c.id)}>
              <span className="flex min-w-0 items-center gap-2">
                {renderIcon?.(c)}
                <span className="flex min-w-0 flex-col items-start gap-0.5">
                  <span>
                    {renderLabel?.(c) ?? c.label}
                    {/* A concrete default renders inline, in ramp order, with just
                        the marker — it's one of the tiers, not a separate kind of
                        choice like the pinned sentinel above. */}
                    {!pinned && c.id === defaultId && (
                      <span className="option-default text-muted font-normal"> {m.model_picker_default()}</span>
                    )}
                  </span>
                  {c.description && (
                    <span className="max-w-68 text-sm font-normal leading-snug text-muted">
                      {c.description}
                    </span>
                  )}
                </span>
              </span>
              {effectiveId === c.id ? (
                <Check size={14} />
              ) : (
                numbered && <span className="option-num text-muted text-xs tabular-nums">{i + 1}</span>
              )}
            </MenuItem>
          ))}
          </div>
        </div>
      )}
      <EscapeScope enabled={open} onEscape={() => { setOpen(false); buttonRef.current?.focus(); }} />
    </div>
  );
}
