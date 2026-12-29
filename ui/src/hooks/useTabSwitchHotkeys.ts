import { useHotkeys } from "@tanstack/react-hotkeys";
import { appHotkeys, tabJumpHotkeys } from "@/utils/hotkeys";
import { rightTabKey, type RightTab } from "@/utils/workspaceTabs";

export function useTabSwitchHotkeys({ panelShown, visibleRightTabs, rightTab, focusOpenedTab, selectRightTab }: {
  panelShown: boolean;
  visibleRightTabs: RightTab[];
  rightTab: RightTab;
  focusOpenedTab: (tab: RightTab, open: () => void) => void;
  selectRightTab: (tab: RightTab) => void;
}) {
  const canSwitchTabs = panelShown && visibleRightTabs.length > 0;
  const cycleTab = (direction: number) => {
    const current = visibleRightTabs.findIndex((tab) => rightTabKey(tab) === rightTabKey(rightTab));
    const tab = visibleRightTabs[(current + direction + visibleRightTabs.length) % visibleRightTabs.length];
    focusOpenedTab(tab, () => selectRightTab(tab));
  };
  useHotkeys([
    { hotkey: appHotkeys["tab.next"], callback: () => cycleTab(1) },
    { hotkey: appHotkeys["tab.previous"], callback: () => cycleTab(-1) },
    { hotkey: appHotkeys["tab.nextArrow"], callback: () => cycleTab(1) },
    { hotkey: appHotkeys["tab.previousArrow"], callback: () => cycleTab(-1) },
    ...tabJumpHotkeys.map((hotkey, index) => ({
      hotkey,
      callback: () => focusOpenedTab(visibleRightTabs[index], () => selectRightTab(visibleRightTabs[index])),
      options: { enabled: canSwitchTabs && index < visibleRightTabs.length },
    })),
  ], { enabled: canSwitchTabs, capture: true, preventDefault: "always", ignoreInputs: false });
}
