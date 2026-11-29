import { useSyncExternalStore } from "react";

export const TAB_GROUP_COLORS = [
  "blue",
  "green",
  "amber",
  "purple",
  "rose",
  "cyan",
  "orange",
  "gray",
] as const;

export type TabGroupColor = (typeof TAB_GROUP_COLORS)[number];

export interface TabGroupPalette {
  /** Solid Chrome-style group pill & underline bar color. */
  accent: string;
  /** Subtle tint used for drag-over feedback or muted badges. */
  pillBg: string;
  /** Contrasting text color on tinted surfaces. */
  pillText: string;
  /** Subtle ring/border around tinted elements. */
  pillBorder: string;
}

const tokenPalette = (name: TabGroupColor): TabGroupPalette => ({
  accent: `var(--tab-group-${name}-accent)`,
  pillBg: `var(--tab-group-${name}-bg)`,
  pillText: `var(--tab-group-${name}-text)`,
  pillBorder: `var(--tab-group-${name}-border)`,
});

export const TAB_GROUP_PALETTES: Record<TabGroupColor, TabGroupPalette> = {
  blue: tokenPalette("blue"),
  green: tokenPalette("green"),
  amber: tokenPalette("amber"),
  purple: tokenPalette("purple"),
  rose: tokenPalette("rose"),
  cyan: tokenPalette("cyan"),
  orange: tokenPalette("orange"),
  gray: tokenPalette("gray"),
};

export interface ChatTabGroup {
  id: string;
  name: string;
  color: TabGroupColor;
  collapsed: boolean;
  tabKeys: string[];
}

const isTabGroupColor = (value: unknown): value is TabGroupColor =>
  typeof value === "string" && (TAB_GROUP_COLORS as readonly string[]).includes(value);

export function loadTabGroups(storageKey: string): ChatTabGroup[] {
  try {
    const raw = localStorage.getItem(storageKey);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed.flatMap((entry): ChatTabGroup[] => {
      if (!entry || typeof entry !== "object") return [];
      const record = entry as Record<string, unknown>;
      if (typeof record.id !== "string" || !record.id) return [];
      const name = typeof record.name === "string" ? record.name : "";
      const color = isTabGroupColor(record.color) ? record.color : "blue";
      const collapsed = Boolean(record.collapsed);
      const rawKeys = Array.isArray(record.tabKeys) ? record.tabKeys : [];
      const tabKeys = [...new Set(rawKeys.filter((id): id is string => typeof id === "string" && id.length > 0))];
      return [{ id: record.id, name, color, collapsed, tabKeys }];
    });
  } catch {
    return [];
  }
}

export function saveTabGroups(storageKey: string, groups: readonly ChatTabGroup[]): void {
  try {
    localStorage.setItem(storageKey, JSON.stringify(groups));
  } catch {
    // Ignore storage quota/security errors in restricted environments.
  }
}

export function nextTabGroupColor(groups: readonly ChatTabGroup[]): TabGroupColor {
  const used = new Set(groups.map((group) => group.color));
  return TAB_GROUP_COLORS.find((color) => !used.has(color)) ?? TAB_GROUP_COLORS[groups.length % TAB_GROUP_COLORS.length];
}

function generateGroupId(): string {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return `tg_${crypto.randomUUID().slice(0, 8)}`;
  }
  return `tg_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 6)}`;
}

export function createTabGroup(
  groups: readonly ChatTabGroup[],
  options: { id?: string; name: string; color?: TabGroupColor; tabKey?: string },
): { groups: ChatTabGroup[]; created: ChatTabGroup } {
  const created: ChatTabGroup = {
    id: options.id ?? generateGroupId(),
    name: options.name.trim(),
    color: options.color ?? nextTabGroupColor(groups),
    collapsed: false,
    tabKeys: options.tabKey ? [options.tabKey] : [],
  };
  const stripped = options.tabKey
    ? groups.map((group) => ({
        ...group,
        tabKeys: group.tabKeys.filter((id) => id !== options.tabKey),
      }))
    : [...groups];
  return { groups: [...stripped, created], created };
}

export function findTabGroup(
  groups: readonly ChatTabGroup[],
  tabKey: string,
): ChatTabGroup | undefined {
  return groups.find((group) => group.tabKeys.includes(tabKey));
}

export function assignTabToGroup(
  groups: readonly ChatTabGroup[],
  tabKey: string,
  targetGroupId: string,
): ChatTabGroup[] {
  if (!groups.some((group) => group.id === targetGroupId)) return [...groups];
  return groups.map((group) => {
    const filtered = group.tabKeys.filter((id) => id !== tabKey);
    if (group.id !== targetGroupId) {
      return filtered.length === group.tabKeys.length ? group : { ...group, tabKeys: filtered };
    }
    return {
      ...group,
      collapsed: false,
      tabKeys: [...filtered, tabKey],
    };
  });
}

export function removeTabFromGroup(
  groups: readonly ChatTabGroup[],
  tabKey: string,
): ChatTabGroup[] {
  return groups.map((group) =>
    group.tabKeys.includes(tabKey)
      ? { ...group, tabKeys: group.tabKeys.filter((id) => id !== tabKey) }
      : group,
  );
}

export function renameTabGroup(
  groups: readonly ChatTabGroup[],
  groupId: string,
  name: string,
): ChatTabGroup[] {
  const trimmed = name.trim();
  return groups.map((group) => (group.id === groupId ? { ...group, name: trimmed } : group));
}

export function recolorTabGroup(
  groups: readonly ChatTabGroup[],
  groupId: string,
  color: TabGroupColor,
): ChatTabGroup[] {
  return groups.map((group) => (group.id === groupId ? { ...group, color } : group));
}

export function toggleTabGroupCollapsed(
  groups: readonly ChatTabGroup[],
  groupId: string,
): ChatTabGroup[] {
  return groups.map((group) =>
    group.id === groupId ? { ...group, collapsed: !group.collapsed } : group,
  );
}

export function ungroupTabGroup(
  groups: readonly ChatTabGroup[],
  groupId: string,
): ChatTabGroup[] {
  return groups.filter((group) => group.id !== groupId);
}

export function replaceTabKeyInGroups(
  groups: readonly ChatTabGroup[],
  oldKey: string,
  newKey: string,
): ChatTabGroup[] {
  if (!oldKey || !newKey || oldKey === newKey) return [...groups];
  return groups.map((group) => {
    if (!group.tabKeys.includes(oldKey)) return group;
    const replaced = group.tabKeys.map((key) => (key === oldKey ? newKey : key));
    return { ...group, tabKeys: [...new Set(replaced)] };
  });
}

const SIDE_CHAT_RAIL_ENABLED_KEY = "side-chat-rail-enabled";
const SIDE_CHAT_RAIL_EVENT = "orx:side-chat-rail-enabled";

export function readSideChatRailEnabled(): boolean {
  try {
    return localStorage.getItem(SIDE_CHAT_RAIL_ENABLED_KEY) !== "false";
  } catch {
    return true;
  }
}

export function writeSideChatRailEnabled(enabled: boolean): void {
  try {
    localStorage.setItem(SIDE_CHAT_RAIL_ENABLED_KEY, String(enabled));
  } catch {
    // Ignore storage quota/security errors.
  }
  if (typeof window !== "undefined") {
    window.dispatchEvent(new Event(SIDE_CHAT_RAIL_EVENT));
  }
}

function subscribeSideChatRailEnabled(callback: () => void): () => void {
  if (typeof window === "undefined") return () => {};
  const onStorage = (event: StorageEvent) => {
    if (event.key === SIDE_CHAT_RAIL_ENABLED_KEY) callback();
  };
  window.addEventListener(SIDE_CHAT_RAIL_EVENT, callback);
  window.addEventListener("storage", onStorage);
  return () => {
    window.removeEventListener(SIDE_CHAT_RAIL_EVENT, callback);
    window.removeEventListener("storage", onStorage);
  };
}

export function useSideChatRailEnabled(): [boolean, (enabled: boolean) => void] {
  const enabled = useSyncExternalStore(
    subscribeSideChatRailEnabled,
    readSideChatRailEnabled,
    () => true,
  );
  return [enabled, writeSideChatRailEnabled];
}
