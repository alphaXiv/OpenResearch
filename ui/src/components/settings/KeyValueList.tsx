import type { ComponentProps, ReactNode } from "react";
import { cn } from "@/components/ui/cn";

export function KeyValueList({ className, ...props }: ComponentProps<"div">) {
  return <div className={cn("grid grid-cols-[auto_1fr] items-baseline gap-x-4.5 gap-y-1.5 text-base", className)} {...props} />;
}

export function KeyValue({ label, children }: { label: string; children: ReactNode }) {
  return (
    <>
      <span className="text-sm text-subtext">{label}</span>
      <span className="wrap-anywhere text-text">{children}</span>
    </>
  );
}
