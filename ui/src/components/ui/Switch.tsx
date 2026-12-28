import type { ButtonHTMLAttributes, HTMLAttributes } from "react";
import { cn } from "./cn";

const BASE = [
  "relative h-6 w-10 flex-none rounded-full border border-border bg-panel",
  "transition-[background,border-color] duration-120 ease-standard",
  "[&_span]:absolute [&_span]:start-[3px] [&_span]:top-[3px] [&_span]:h-4 [&_span]:w-4",
  "[&_span]:rounded-full [&_span]:bg-subtext [&_span]:transition-[translate,background] [&_span]:duration-120 [&_span]:ease-standard",
  "hover:border-border-strong",
  "disabled:cursor-default disabled:opacity-45 focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus focus-visible:outline-offset-2",
].join(" ");

function classes(checked: boolean, className?: string) {
  return cn(BASE, checked && "border-text bg-text [&_span]:translate-x-4 rtl:[&_span]:-translate-x-4 [&_span]:bg-background", className);
}

export function Switch({ checked = false, className, children, ...props }: ButtonHTMLAttributes<HTMLButtonElement> & { title?: never; checked?: boolean }) {
  return <button role="switch" aria-checked={checked} className={classes(checked, className)} {...props} title="">{children ?? <span />}</button>;
}

export function SwitchIndicator({ checked = false, className, ...props }: HTMLAttributes<HTMLSpanElement> & { checked?: boolean }) {
  return <span className={classes(checked, className)} {...props}><span /></span>;
}
