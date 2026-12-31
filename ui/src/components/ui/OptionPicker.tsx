import { useId, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { Check, ChevronDown } from "lucide-react";
import type { OptionChoice } from "@/api/api";
import { usePopover } from "@/hooks/usePopover";
import { cn } from "./cn";
import { EscapeScope } from "./EscapeScope";
import { IconButton } from "./IconButton";
import { MenuItem } from "./MenuItem";

export function OptionPicker({
  triggerIcon,
  choices,
  value,
  placeholder,
  ariaLabelledBy,
  header,
  disabled = false,
  title,
  searchPlaceholder,
  renderIcon,
  renderLabel,
  floating = false,
  onSelect,
}: {
  triggerIcon?: ReactNode;
  choices: OptionChoice[];
  value: string | null;
  placeholder?: string;
  ariaLabelledBy?: string;
  header?: string;
  disabled?: boolean;
  title?: string;
  searchPlaceholder?: string;
  renderIcon?: (choice: OptionChoice) => ReactNode;
  renderLabel?: (choice: OptionChoice) => ReactNode;
  floating?: boolean;
  onSelect: (id: string) => void;
}) {
  const buttonRef = useRef<HTMLButtonElement>(null);
  const valueId = useId();
  const { open, setOpen, ref } = usePopover(buttonRef);
  const menuRef = useRef<HTMLDivElement>(null);
  const [filter, setFilter] = useState("");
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
      const downward = below >= needed || below >= above;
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
  }, [open, floating, filter, choices.length, ref]);
  if (choices.length === 0) return null;

  const effectiveId = value ?? (placeholder !== undefined ? null : choices[0]?.id ?? null);
  const current = choices.find((c) => c.id === effectiveId);
  const visible = choices.filter((c) => `${c.label} ${c.id}`.toLowerCase().includes(filter.toLowerCase()));
  const label = current?.label ?? placeholder ?? choices.at(0)?.label ?? "";

  const toggleMenu = () => {
    setFilter("");
    setOpen((value) => !value);
  };

  const choose = (id: string) => {
    onSelect(id);
    setOpen(false);
    buttonRef.current?.focus();
  };

  return (
    <div className={cn("option-picker relative inline-flex", !triggerIcon && "w-full")} ref={ref}>
      {triggerIcon ? (
        <IconButton ref={buttonRef} size="small" active={open} aria-label={title ?? header ?? label} aria-haspopup="menu" aria-expanded={open} disabled={disabled} onClick={toggleMenu}>
          {triggerIcon}
        </IconButton>
      ) : (
      <button
        ref={buttonRef}
        type="button"
        className="inline-flex h-9 w-full items-center justify-between gap-2 rounded-md border border-border bg-background px-3 text-sm font-normal text-text transition-colors duration-120 ease-standard hover:bg-surface disabled:opacity-45"
        title={title}
        aria-labelledby={ariaLabelledBy ? `${ariaLabelledBy} ${valueId}` : undefined}
        aria-haspopup="menu"
        aria-expanded={open}
        disabled={disabled}
        onClick={toggleMenu}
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
          className={cn("option-menu absolute top-[calc(100%_+_4px)] start-0 max-h-95 flex flex-col bg-background border border-border rounded-lg shadow-menu z-50 overflow-hidden p-1.5", triggerIcon ? "min-w-47.5" : "min-w-full text-text")}>
          {header && <div className="flex items-center justify-between gap-2 text-sm font-medium text-text pt-2.5 px-2 pb-1.5">{header}</div>}
          {searchPlaceholder && <input autoFocus aria-label={searchPlaceholder} placeholder={searchPlaceholder} value={filter} onChange={(e) => setFilter(e.target.value)} className="mb-2 shrink-0 border-b border-border bg-background px-2 py-2 text-sm outline-none" />}
          <div className="min-h-0 overflow-y-auto">
          {visible.map((c) => (
            <MenuItem type="button" key={c.id} onClick={() => choose(c.id)}>
              <span className="flex min-w-0 items-center gap-2">
                {renderIcon?.(c)}
                <span className="flex min-w-0 flex-col items-start gap-0.5">
                  <span>{renderLabel?.(c) ?? c.label}</span>
                  {c.description && (
                    <span className="max-w-68 text-sm font-normal leading-snug text-muted">
                      {c.description}
                    </span>
                  )}
                </span>
              </span>
              {effectiveId === c.id && <Check size={14} />}
            </MenuItem>
          ))}
          </div>
        </div>
      )}
      <EscapeScope enabled={open} onEscape={() => { setOpen(false); buttonRef.current?.focus(); }} />
    </div>
  );
}
