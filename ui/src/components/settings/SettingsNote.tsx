import type { ComponentProps } from "react";
import { cn } from "@/components/ui/cn";

export function SettingsNote({ className, ...props }: ComponentProps<"p">) {
  return (
    <p
      className={cn("mt-2.5 mb-0 rounded-md border border-accent-amber bg-accent-amber-subtle px-2.5 py-2 text-base font-medium text-accent-amber", className)}
      {...props}
    />
  );
}
