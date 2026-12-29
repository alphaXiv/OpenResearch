import { useEffect, useEffectEvent, useRef } from "react";

export function useOnChatChange(activeId: string | null, onChange: () => void) {
  const handledRef = useRef<string | null | undefined>(undefined);
  const handleChange = useEffectEvent(onChange);
  useEffect(() => {
    if (handledRef.current === activeId) return;
    handledRef.current = activeId;
    handleChange();
  }, [activeId]);
}
