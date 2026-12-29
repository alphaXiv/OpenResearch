import type { ReactNode } from "react";
import { navigateKeyboardRow } from "@/utils/keyboardNavigation";
import { m } from "@/paraglide/messages.js";
import type { SettingsSection } from "@/utils/workspaceState";
import { cn } from "@/components/ui/cn";

export type SettingsTab = SettingsSection;

type SettingsTabItem = {
  id: SettingsTab;
  label: () => string;
  activeTabs: SettingsTab[];
  scope: "app" | "machine";
};

const SETTINGS_TABS: SettingsTabItem[] = [
  { id: "general", label: m.settings_page_general, activeTabs: ["general", "settings", "storage"], scope: "app" },
  { id: "appearance", label: m.settings_appearance_heading, activeTabs: ["appearance"], scope: "app" },
  { id: "agents", label: m.settings_page_harnesses, activeTabs: ["agents"], scope: "machine" },
  { id: "compute", label: m.settings_page_compute, activeTabs: ["compute", "openresearch", "instances"], scope: "machine" },
  { id: "integrations", label: m.settings_page_integrations, activeTabs: ["integrations"], scope: "machine" },
  { id: "environment", label: m.settings_page_environment, activeTabs: ["environment"], scope: "machine" },
];

export function SettingsHeader({
  active,
  onSelect,
  onPreload,
  leading,
}: {
  active: SettingsTab;
  onSelect: (tab: SettingsTab) => void;
  onPreload?: (tab: SettingsTab) => void;
  leading: ReactNode;
}) {
  return (
    <header className="mx-auto flex w-full max-w-readable shrink-0 flex-col gap-2 px-8 pt-8">
      <div className="flex items-center gap-2">
        {leading}
        <h1 tabIndex={-1} className="m-0 text-3xl font-semibold text-text">{m.settings_page_settings()}</h1>
      </div>
      <div
        role="tablist"
        aria-label={m.settings_page_settings()}
        className="flex items-center gap-1 overflow-x-auto border-b border-border py-1 [scrollbar-width:none]"
        onKeyDown={navigateKeyboardRow}
      >
        {SETTINGS_TABS.map((item, index) => {
          const selected = item.activeTabs.includes(active);
          const startsMachineGroup = index > 0 && item.scope === "machine" && SETTINGS_TABS[index - 1].scope === "app";
          return (
            <div key={item.id} className="contents">
              {startsMachineGroup && <span aria-hidden="true" className="mx-1 h-4 w-px shrink-0 bg-border-variant" />}
              <button
                type="button"
                role="tab"
                aria-selected={selected}
                tabIndex={selected ? 0 : -1}
                data-keyboard-horizontal-item
                className={cn("relative inline-flex h-9 shrink-0 items-center whitespace-nowrap rounded-md px-3 text-sm hover:text-text focus-visible:outline-2 focus-visible:outline-focus focus-visible:-outline-offset-2", selected ? "font-medium text-text after:absolute after:inset-x-3 after:-bottom-1.25 after:h-0.5 after:bg-text" : "text-subtext")}
                onMouseEnter={() => onPreload?.(item.id)}
                onFocus={() => onPreload?.(item.id)}
                onClick={() => onSelect(item.id)}
              >
                {item.label()}
              </button>
            </div>
          );
        })}
      </div>
    </header>
  );
}
