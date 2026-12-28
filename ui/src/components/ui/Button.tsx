import type { AnchorHTMLAttributes, ComponentProps } from "react";
import { cn } from "./cn";

type ButtonVariant = "default" | "primary" | "inverse" | "ghost" | "danger" | "warning" | "purple" | "amber";
type ButtonSize = "default" | "small" | "compact" | "large";

const BASE = [
  "btn inline-flex shrink-0 items-center justify-center gap-1.5 whitespace-nowrap border font-medium",
  "transition-[background,border-color,color] duration-120 ease-standard",
  "focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-text focus-visible:outline-offset-2",
  "disabled:cursor-default disabled:opacity-45",
].join(" ");

const VARIANTS: Record<ButtonVariant, string> = {
  default: "border-border bg-surface-bright text-text shadow-hairline [&:hover:not(:disabled)]:bg-button-hover [&:active:not(:disabled)]:bg-button-active",
  primary: "border-primary bg-primary text-background [&:hover:not(:disabled)]:border-primary-hover [&:hover:not(:disabled)]:bg-primary-hover [&:active:not(:disabled)]:border-primary-active [&:active:not(:disabled)]:bg-primary-active",
  inverse: "border-transparent bg-text text-background [&:hover:not(:disabled)]:bg-text/90 [&:active:not(:disabled)]:bg-text/80",
  ghost: "border-transparent bg-transparent text-text [&:hover:not(:disabled)]:bg-button-hover [&:active:not(:disabled)]:bg-button-active [&.active]:bg-surface [&.active]:text-muted",
  danger: "border-border bg-background text-primary [&:hover:not(:disabled)]:bg-danger-hover [&:active:not(:disabled)]:bg-danger-active",
  warning: "border-accent-amber bg-background text-accent-amber [&:hover:not(:disabled)]:bg-accent-amber-subtle [&:active:not(:disabled)]:bg-highlight",
  purple: "border-transparent bg-accent-purple-subtle text-accent-purple [&:hover:not(:disabled)]:bg-accent-purple/15 [&:active:not(:disabled)]:bg-accent-purple/20",
  amber: "border-transparent bg-accent-amber-subtle text-accent-amber [&:hover:not(:disabled)]:bg-accent-amber/15 [&:active:not(:disabled)]:bg-accent-amber/20",
};

const SIZES: Record<ButtonSize, string> = {
  default: "h-8 rounded-md px-3.5 text-sm",
  small: "h-7 rounded-sm px-2.5 text-sm",
  compact: "h-6 rounded-sm px-2 text-menu",
  large: "h-11 rounded-lg px-6 text-base",
};

function classes(variant: ButtonVariant, size: ButtonSize, active: boolean, className?: string) {
  return cn(BASE, VARIANTS[variant], SIZES[size], active && "active", className);
}

export type ButtonProps = ComponentProps<"button"> & {
  title?: never;
  active?: boolean;
  variant?: ButtonVariant;
  size?: ButtonSize;
};

export function Button({ active = false, variant = "default", size = "default", className, ...props }: ButtonProps) {
  // An empty title blocks native tooltips inherited from ancestors.
  return <button className={classes(variant, size, active, className)} {...props} title="" />;
}

export type ButtonLinkProps = AnchorHTMLAttributes<HTMLAnchorElement> & {
  title?: never;
  active?: boolean;
  variant?: ButtonVariant;
  size?: ButtonSize;
};

export function ButtonLink({ active = false, variant = "default", size = "default", className, ...props }: ButtonLinkProps) {
  return <a className={classes(variant, size, active, className)} {...props} title="" />;
}
