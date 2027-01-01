import type { ComponentProps } from "react";
import { IconButton } from "./IconButton";
import { Tooltip } from "./Tooltip";

export const TooltipIconButton = ({ label, tooltipClassName, ...props }: ComponentProps<typeof IconButton> & { label: string; tooltipClassName?: string }) => (
  <Tooltip interactive content={label} className={tooltipClassName}>
    <IconButton aria-label={label} {...props} />
  </Tooltip>
);
