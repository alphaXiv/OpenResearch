import type { ComponentProps } from "react";
import { Toaster as SonnerToaster } from "sonner";
import { useThemePreference } from "@/utils/theme";

export function Toaster(props: ComponentProps<typeof SonnerToaster>) {
  const [theme] = useThemePreference();
  return <SonnerToaster theme={theme} {...props} />;
}
