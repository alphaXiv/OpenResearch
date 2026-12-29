import { useCallback, useEffect, useRef, useState, type MouseEvent as ReactMouseEvent, type RefObject } from "react";

export function useTranscriptScroll({ threadRef, threadInnerRef, threadMounted, bottomThreshold }: {
  threadRef: RefObject<HTMLDivElement | null>;
  threadInnerRef: RefObject<HTMLDivElement | null>;
  threadMounted: boolean;
  bottomThreshold: number;
}) {
  const scrollToEndRef = useRef<(() => void) | null>(null);
  const stickToBottom = useRef(true);
  const programmaticScroll = useRef<number | null>(null);
  const lastTranscriptTop = useRef(0);
  const lastTranscriptSize = useRef("");
  const [transcriptAtBottom, setTranscriptAtBottom] = useState(true);
  const updateTranscriptBottom = useCallback((el: HTMLDivElement) => {
    const distance = el.scrollHeight - el.scrollTop - el.clientHeight;
    const atBottom = distance < bottomThreshold;
    const nearBottom = distance < 60;
    const programmatic = programmaticScroll.current !== null && Math.abs(el.scrollTop - programmaticScroll.current) <= 1;
    const movedUp = el.scrollTop < lastTranscriptTop.current;
    // Chromium can reset the offset while the pane resizes; that is no user scroll, and the resize re-pins.
    const size = `${el.clientWidth}x${el.clientHeight}`;
    const resized = lastTranscriptSize.current !== "" && size !== lastTranscriptSize.current;
    programmaticScroll.current = null;
    lastTranscriptTop.current = el.scrollTop;
    lastTranscriptSize.current = size;
    if (!programmatic && !resized) stickToBottom.current = distance <= 1 || (nearBottom && !movedUp);
    setTranscriptAtBottom(atBottom);
  }, [bottomThreshold]);
  const pinTranscriptToBottom = useCallback(() => {
    stickToBottom.current = true;
    setTranscriptAtBottom(true);
    scrollToEndRef.current?.();
  }, []);
  useEffect(() => {
    const el = threadRef.current;
    const inner = threadInnerRef.current;
    if (!el || !inner) return undefined;
    const sync = () => {
      if (stickToBottom.current) scrollToEndRef.current?.();
      else setTranscriptAtBottom(el.scrollHeight - el.scrollTop - el.clientHeight < bottomThreshold);
    };
    sync();
    const observer = new ResizeObserver(sync);
    observer.observe(el);
    observer.observe(inner);
    return () => observer.disconnect();
  }, [threadRef, threadInnerRef, threadMounted, bottomThreshold]);

  const scrollToTranscriptBottom = useCallback((event: ReactMouseEvent<HTMLButtonElement>) => {
    event.currentTarget.blur();
    pinTranscriptToBottom();
  }, [pinTranscriptToBottom]);

  return {
    scrollToEndRef, stickToBottom, programmaticScroll, transcriptAtBottom,
    updateTranscriptBottom, pinTranscriptToBottom, scrollToTranscriptBottom,
  };
}
