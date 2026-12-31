import { createElement, type ComponentProps } from "react";
import { cn } from "./cn";

type InlineLinkElement = "button" | "a" | "span";

export function InlineLink<T extends InlineLinkElement = "button">({ as, className, ...props }: { as?: T } & ComponentProps<T>) {
  return createElement(as ?? "button", {
    ...props,
    className: cn(
      "cursor-pointer text-start underline decoration-border-strong decoration-[0.6px] underline-offset-3 transition-colors duration-140 ease-standard hover:text-text focus-visible:text-text focus-visible:outline focus-visible:outline-focus focus-visible:outline-offset-2",
      className,
    ),
  });
}
