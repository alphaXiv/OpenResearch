import { useState } from "react";
import { User } from "lucide-react";
import { useMachines } from "../../machineSelection";
import { m } from "../../paraglide/messages.js";
import { cn } from "../ui/cn";

export function useYouName(): string {
  const user = useMachines().owner.queries.useOpenResearchAccount().data?.user;
  const name = user ? [user.firstName, user.lastName].filter(Boolean).join(" ") : "";
  return name || m.swarm_you();
}

export function YouAvatar({ size, iconSize = size, className }: { size: number; iconSize?: number; className?: string }) {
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
  return <User size={iconSize} className={cn("shrink-0 text-subtext", className)} aria-hidden="true" />;
}
