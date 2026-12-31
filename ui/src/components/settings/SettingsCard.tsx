import type { ComponentProps } from "react";
import { cn } from "@/components/ui/cn";

export function SettingsCard({ className, ...props }: ComponentProps<"div">) {
  return <div className={cn("mb-4 rounded-lg border border-border bg-background px-4.5 py-4", className)} {...props} />;
}
