import type { ComponentProps, ReactNode } from "react";
import { Menu } from "@base-ui/react/menu";
import { Check } from "lucide-react";
import type { OptionChoice } from "@/api/api";
import { m } from "@/paraglide/messages.js";
import { cn } from "@/components/ui/cn";

export function PickerTrigger({ className, ...props }: ComponentProps<"button">) {
  return (
    <button
      type="button"
      className={cn("inline-flex h-7 min-w-0 shrink-0 items-center gap-1.5 rounded-md px-2 text-sm text-subtext whitespace-nowrap transition-[background,color] duration-150 ease-standard hover:bg-hover-muted hover:text-text data-[popup-open]:bg-hover-muted data-[popup-open]:text-text", className)}
      {...props}
    />
  );
}

export function PickerRow({ className, ...props }: ComponentProps<"div">) {
  return (
    <div
      className={cn("flex min-h-8 w-full items-center justify-between gap-2 rounded-sm px-2 py-1.5 text-start text-sm text-text outline-none transition-[background,color] duration-120 ease-standard data-[highlighted]:bg-surface data-[popup-open]:bg-surface focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus focus-visible:-outline-offset-2", className)}
      {...props}
    />
  );
}

export function PickerRadioItem({ choice, icon, isDefault }: { choice: OptionChoice; icon?: ReactNode; isDefault: boolean }) {
  return (
    <Menu.RadioItem value={choice.id} closeOnClick label={choice.label} render={<PickerRow className="items-start" />}>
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
