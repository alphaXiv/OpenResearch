import type { ComponentProps } from "react";
import { cn } from "@/components/ui/cn";

export function SettingsRow({ className, ...props }: ComponentProps<"div">) {
  return (
    <div
      className={cn(
        "flex items-center justify-between gap-6 border-t border-t-border-variant pt-3.5 first:border-t-0 first:pt-0 [&+&]:mt-3.5",
        className,
      )}
      {...props}
    />
  );
}

export function SettingsRowDescription({ className, ...props }: ComponentProps<"p">) {
  return <p className={cn("mt-1 mb-0 text-sm leading-relaxed text-text", className)} {...props} />;
}
