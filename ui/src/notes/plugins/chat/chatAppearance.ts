export const CHAT_COMPOSER_DENSITIES = ["standard", "compact"] as const;
export const CHAT_THEMES = ["inherit", "paper", "warm", "dark"] as const;

type ChatComposerDensity = (typeof CHAT_COMPOSER_DENSITIES)[number];
type ChatTheme = (typeof CHAT_THEMES)[number];

export interface ChatAppearance {
  composerDensity: ChatComposerDensity;
  chatTheme: ChatTheme;
}

export function resolveChatAppearance(props?: Record<string, unknown>): ChatAppearance {
  const density = props?.composerDensity;
  const theme = props?.chatTheme;
  return {
    composerDensity: density === "compact" ? "compact" : "standard",
    chatTheme: theme === "paper" || theme === "warm" || theme === "dark" ? theme : "inherit",
  };
}

const STORAGE_KEY = "openresearch-notes-chat-appearance";

export function loadChatAppearance(): ChatAppearance {
  try {
    const raw = typeof localStorage !== "undefined" ? localStorage.getItem(STORAGE_KEY) : null;
    const parsed: unknown = raw ? JSON.parse(raw) : undefined;
    const isRec = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);
    return resolveChatAppearance(isRec(parsed) ? parsed : undefined);
  } catch {
    return resolveChatAppearance();
  }
}

export function saveChatAppearance(props: ChatAppearance): void {
  try {
    if (typeof localStorage !== "undefined") localStorage.setItem(STORAGE_KEY, JSON.stringify(resolveChatAppearance({ ...props })));
  } catch {
    // Ignore storage quota / privacy-mode failures.
  }
}
