import type { ComponentProps, ElementType } from "react";
import { Button } from "@/components/ui";
import { cn } from "@/components/ui/cn";

type Props = ComponentProps<typeof Button> & { as?: ElementType; label?: string };

export const BarButton = ({ as: Component = Button, className, ...props }: Props) => (
  <Component size="small" className={cn("[&:hover:not(:disabled)]:bg-hover-muted [&.active]:bg-hover-muted", className)} {...props} />
);
