import type { ComponentProps } from "react";
import { cn } from "@/components/ui/cn";
import { SettingsCard } from "./SettingsCard";

export function AgentCard({ className, ...props }: ComponentProps<"div">) {
  return <SettingsCard className={cn("mb-3 p-0", className)} {...props} />;
}

export function AgentCardRow(props: Omit<ComponentProps<"div">, "className">) {
  return <div className="flex min-h-15.5 items-center gap-3 rounded-lg px-3.75 py-2" {...props} />;
}
