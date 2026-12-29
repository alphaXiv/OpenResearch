import { useEffect, useRef } from "react";

export function useCrowdRail(crowd: (closePanel: (() => void) | null) => void, crowding: boolean, closePanel: () => void) {
  const closePanelRef = useRef(closePanel);
  closePanelRef.current = closePanel;
  useEffect(() => {
    crowd(crowding ? () => closePanelRef.current() : null);
    return () => crowd(null);
  }, [crowd, crowding]);
}
