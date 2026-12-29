import { Monitor, X } from "lucide-react";
import { useEffect, useState } from "react";
import { m } from "@/paraglide/messages.js";

import { ButtonLink, IconButton } from "@/components/ui";

const DISMISSED_KEY = "desktop-app-banner-dismissed-on";
const RELEASES = "https://github.com/alphaXiv/OpenResearch/releases/latest";

function asset(): string | null {
  const { platform } = navigator;
  if (platform.includes("Mac")) return "OpenResearch.dmg";
  if (platform.includes("Win")) return "OpenResearch-Setup.exe";
  if (platform.includes("Linux x86_64")) return "OpenResearch-x86_64.AppImage";
  if (platform.includes("Linux aarch64")) return "OpenResearch-aarch64.AppImage";
  return null;
}

function today(): string {
  return new Date().toDateString();
}

function dismissedToday(): boolean {
  try {
    return localStorage.getItem(DISMISSED_KEY) === today();
  } catch {
    return false;
  }
}

export function DesktopAppBanner() {
  const [dismissed, setDismissed] = useState(dismissedToday);
  useEffect(() => {
    const recheck = () => setDismissed(dismissedToday());
    window.addEventListener("focus", recheck);
    return () => window.removeEventListener("focus", recheck);
  }, []);
  if ("__ORX_DESKTOP__" in window || dismissed) return null;

  const dismiss = () => {
    try {
      localStorage.setItem(DISMISSED_KEY, today());
    } catch {
    }
    setDismissed(true);
  };

  const file = asset();
  return (
    <div className="desktop-app-banner flex items-center gap-2 shrink-0 py-1.5 px-3.5 text-sm text-text bg-accent-blue-subtle border-b border-b-accent-blue-border">
      <Monitor size={14} className="shrink-0 text-accent-blue-strong" />
      <span className="min-w-0">{m.desktop_app_banner_text()}</span>
      <ButtonLink
        size="small"
        href={file ? `${RELEASES}/download/${file}` : RELEASES}
        target={file ? undefined : "_blank"}
        rel="noreferrer"
      >
        {m.desktop_app_banner_download()}
      </ButtonLink>
      <IconButton type="button" size="small" className="ms-auto" aria-label={m.desktop_app_banner_dismiss()} onClick={dismiss}>
        <X size={14} />
      </IconButton>
    </div>
  );
}
