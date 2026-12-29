import { useRef, type RefObject } from "react";
import { LOCAL_PREFIX } from "@/queries/chatState";
import { riseIntoPlace } from "@/utils/chat/riseIntoPlace";

export type MessageRise = ReturnType<typeof useMessageRise>;

export function useMessageRise(threadRef: RefObject<HTMLElement | null>, threadInnerRef: RefObject<HTMLElement | null>) {
  const statusLineRef = useRef<HTMLDivElement>(null);
  const sentTail = () => {
    let sent: string | null = null;
    return (started: boolean) => {
      const bubble = [...threadInnerRef.current?.querySelectorAll(".msg-user") ?? []].at(-1);
      const row = bubble?.closest<HTMLElement>("[data-message-id]");
      if (!bubble || !row) return null;
      if (started ? bubble.textContent !== sent : !row.dataset.messageId?.startsWith(LOCAL_PREFIX)) return null;
      sent = bubble.textContent;
      const status = statusLineRef.current;
      return { rising: status ? [row, status] : [row], fading: status };
    };
  };
  const riseSentMessage = () => riseIntoPlace(threadRef, threadInnerRef, sentTail(), 500);
  const riseSteer = () => {
    const waiting = () => threadInnerRef.current?.querySelector(".msg-steer-pending");
    const waitingBefore = waiting()?.childElementCount ?? 0;
    riseIntoPlace(threadRef, threadInnerRef, () => {
      const steers = waiting();
      const label = steers?.lastElementChild;
      const steer = label?.previousElementSibling;
      if (!steers || steers.childElementCount <= waitingBefore || !(steer instanceof HTMLElement) || !(label instanceof HTMLElement)) return null;
      return { rising: [steer, label], fading: waitingBefore === 0 ? label : null };
    }, 3000);
  };
  return { statusLineRef, riseSentMessage, riseSteer };
}
