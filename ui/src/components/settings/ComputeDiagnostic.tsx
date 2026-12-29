import type { ComponentProps } from "react";
import { cn } from "@/components/ui/cn";

export function ComputeDiagnostic({ className, ...props }: ComponentProps<"p">) {
  return (
    <p
      className={cn("mt-3 mb-0 border-s-2 border-s-accent-red ps-3 font-sans text-base leading-relaxed text-text whitespace-pre-wrap", className)}
      {...props}
    />
  );
}
