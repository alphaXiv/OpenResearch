import { useCallback, useEffect, useRef, useState } from "react";
import { riseSentMessage, riseSteeredMessage } from "@/utils/chat/riseIntoPlace";

export type TranscriptScroll = ReturnType<typeof useTranscriptScroll>;

export function useTranscriptScroll(threadMounted: boolean, bottomThreshold: number) {
  const threadRef = useRef<HTMLDivElement>(null);
  const threadInnerRef = useRef<HTMLDivElement>(null);
  const statusLineRef = useRef<HTMLDivElement>(null);
  const scrollToEndRef = useRef<(() => void) | null>(null);
  const stickToBottom = useRef(true);
  const programmaticScroll = useRef<number | null>(null);
  const lastTop = useRef(0);
  const lastSize = useRef("");
  const [atBottom, setAtBottom] = useState(true);

  const onScroll = (el: HTMLDivElement) => {
    const distance = el.scrollHeight - el.scrollTop - el.clientHeight;
    const programmatic = programmaticScroll.current !== null && Math.abs(el.scrollTop - programmaticScroll.current) <= 1;
    const movedUp = el.scrollTop < lastTop.current;
    // Chromium can reset the offset while the pane resizes; that is no user scroll, and the resize re-pins.
    const size = `${el.clientWidth}x${el.clientHeight}`;
    const resized = lastSize.current !== "" && size !== lastSize.current;
    programmaticScroll.current = null;
    lastTop.current = el.scrollTop;
    lastSize.current = size;
    if (!programmatic && !resized) stickToBottom.current = distance <= 1 || (distance < 60 && !movedUp);
    setAtBottom(distance < bottomThreshold);
  };
  const pinToBottom = useCallback(() => {
    stickToBottom.current = true;
    setAtBottom(true);
    scrollToEndRef.current?.();
  }, []);
  useEffect(() => {
    const el = threadRef.current;
    const inner = threadInnerRef.current;
    if (!el || !inner) return undefined;
    const sync = () => {
      if (stickToBottom.current) scrollToEndRef.current?.();
      else setAtBottom(el.scrollHeight - el.scrollTop - el.clientHeight < bottomThreshold);
    };
    sync();
    const observer = new ResizeObserver(sync);
    observer.observe(el);
    observer.observe(inner);
    return () => observer.disconnect();
  }, [threadMounted, bottomThreshold]);

  return {
    threadRef, threadInnerRef, statusLineRef, scrollToEndRef, stickToBottom, programmaticScroll, atBottom, onScroll, pinToBottom,
    riseSentMessage: () => riseSentMessage(threadRef, threadInnerRef, statusLineRef),
    riseSteeredMessage: () => riseSteeredMessage(threadRef, threadInnerRef),
  };
}
