import { useState, type ReactNode } from "react";
import { User } from "lucide-react";
import { useMachines } from "@/hooks/useMachines";
import { m } from "@/paraglide/messages.js";
import { cn } from "@/components/ui/cn";

export function useOwnName(): string {
  const { useOpenResearchAccount, useAlphaXivMe } = useMachines().owner.queries;
  const user = useOpenResearchAccount().data?.user;
  const profileName = useAlphaXivMe().data?.name;
  if (!user) return "";
  return profileName ?? [user.firstName, user.lastName].filter(Boolean).join(" ");
}

export function useYouName(): string {
  return useOwnName() || m.swarm_you();
}

export function YouAvatar({ size, iconSize = size, className, fallback }: { size: number; iconSize?: number; className?: string; fallback?: ReactNode }) {
  const avatarUrl = useMachines().owner.queries.useAlphaXivMe().data?.avatarUrl;
  const [failedUrl, setFailedUrl] = useState<string | null>(null);

  if (avatarUrl && avatarUrl !== failedUrl) {
    return (
      <img
        src={avatarUrl}
        alt=""
        width={size}
        height={size}
        className={cn("aspect-square shrink-0 rounded-full object-cover", className)}
        onError={() => setFailedUrl(avatarUrl)}
      />
    );
  }
  return fallback ?? <User size={iconSize} className={cn("shrink-0 text-subtext", className)} aria-hidden="true" />;
}
