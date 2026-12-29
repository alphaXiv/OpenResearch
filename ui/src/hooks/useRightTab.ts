import { useMemo, useRef, useState } from "react";
import type { Pane } from "@/utils/workspaceState";
import { paneTab, type RightTab } from "@/utils/workspaceTabs";

export function useRightTab(pane: Pane | undefined, href: string) {
  const [consumedLine, setConsumedLine] = useState<number | null>(null);
  const [lineJump, setLineJump] = useState(0);
  const paneKey = JSON.stringify(pane ?? null);
  const visitKey = `${href}\n${paneKey}\n${lineJump}`;
  const lineVisit = useRef({ key: "", value: 0 });
  if (lineVisit.current.key !== visitKey) lineVisit.current = { key: visitKey, value: lineVisit.current.value + 1 };
  const lineVisitValue = lineVisit.current.value;
  const paneVisit = useRef({ key: paneKey, value: 0 });
  if (paneVisit.current.key !== paneKey) paneVisit.current = { key: paneKey, value: paneVisit.current.value + 1 };
  const rightTab = useMemo<RightTab>(() => {
    const tab = pane ? paneTab(pane) : "experiments";
    return typeof tab === "object" && "path" in tab && tab.line && consumedLine !== lineVisitValue
      ? { ...tab, lineScrollRequest: lineVisitValue } : tab;
  }, [pane, consumedLine, lineVisitValue]);
  return { rightTab, paneVisit, setConsumedLine, setLineJump };
}
