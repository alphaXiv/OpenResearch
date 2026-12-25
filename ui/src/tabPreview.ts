import type { KeyboardEvent, MouseEvent } from "react";

export type TabOpenIntent = "preview" | "keepOpen";

export function openIntentForKey(key: string): TabOpenIntent | null {
  if (key === "Enter") return "keepOpen";
  if (key === " ") return "preview";
  return null;
}

interface TabOpenGestureOptions {
  stopPropagation?: boolean;
}

export function tabOpenGestureHandlers<T extends HTMLElement>(
  open: (intent: TabOpenIntent) => void,
  options: TabOpenGestureOptions = {},
) {
  const stopPropagation = (event: MouseEvent<T> | KeyboardEvent<T>) => {
    if (options.stopPropagation) event.stopPropagation();
  };
  return {
    onClick: (event: MouseEvent<T>) => {
      stopPropagation(event);
      open("preview");
    },
    onDoubleClick: (event: MouseEvent<T>) => {
      stopPropagation(event);
      open("keepOpen");
    },
    onAuxClick: (event: MouseEvent<T>) => {
      if (event.button !== 1) return;
      event.preventDefault();
      stopPropagation(event);
      open("keepOpen");
    },
    onKeyDown: (event: KeyboardEvent<T>) => {
      const intent = openIntentForKey(event.key);
      if (!intent) return;
      event.preventDefault();
      stopPropagation(event);
      open(intent);
    },
  };
}
