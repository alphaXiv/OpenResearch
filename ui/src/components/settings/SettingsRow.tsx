import type { ComponentProps, ReactNode } from "react";
import { cn } from "@/components/ui/cn";

export function SettingsRow({ title, description, className, children }: { title?: ReactNode; description?: ReactNode; className?: string; children?: ReactNode }) {
  return (
    <div className={cn("flex items-center justify-between gap-6 border-t border-t-border-variant pt-3.5 first:border-t-0 first:pt-0 [&+&]:mt-3.5", className)}>
      {title && (
        <div className="min-w-0">
          <div className="text-base font-medium">{title}</div>
          {description && <SettingsRowDescription>{description}</SettingsRowDescription>}
        </div>
      )}
      {children}
    </div>
  );
}

export function SettingsRowDescription({ className, ...props }: ComponentProps<"p">) {
  return <p className={cn("mt-1 mb-0 text-sm leading-relaxed text-text", className)} {...props} />;
}
