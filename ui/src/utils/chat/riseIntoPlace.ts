import type { RefObject } from "react";
import { LOCAL_PREFIX } from "@/queries/chatState";

function riseIntoPlace(
  threadRef: RefObject<HTMLElement | null>,
  innerRef: RefObject<HTMLElement | null>,
  arrived: (started: boolean) => { rising: HTMLElement[]; fading?: Element | null } | null,
  waitMs: number,
) {
  if (matchMedia("(prefers-reduced-motion: reduce)").matches) return;

  const userScroll = ["wheel", "touchmove", "pointerdown", "keydown"] as const;
  const giveUpAt = performance.now() + waitMs;
  const raised = new Map<HTMLElement, number>();
  let tail: { rising: HTMLElement[] } | null = null;
  let from = innerRef.current?.getBoundingClientRect().top;
  let listening: HTMLElement | null = null;
  let start: number | null = null;
  let pushed = 0;
  let frame = 0;

  const stop = () => {
    cancelAnimationFrame(frame);
    innerRef.current?.style.removeProperty("transform");
    for (const element of raised.keys()) element.style.removeProperty("transform");
    for (const type of userScroll) listening?.removeEventListener(type, stop);
  };
  const step = (now: number) => {
    const thread = threadRef.current;
    const inner = innerRef.current;
    if (thread && listening !== thread) {
      for (const type of userScroll) listening?.removeEventListener(type, stop);
      for (const type of userScroll) thread.addEventListener(type, stop, { passive: true });
      listening = thread;
    }

    const settled = inner ? inner.getBoundingClientRect().top - pushed : undefined;
    const found = thread && inner ? arrived(start !== null) : null;
    if (start === null) {
      if (!found) {
        from = settled;
        if (now < giveUpAt) frame = requestAnimationFrame(step);
        else stop();
        return;
      }
      start = now;
      found.fading?.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 250, delay: 350, easing: "ease", fill: "backwards" });
    }
    if (found) tail = found;
    const risen = tail?.rising ?? [];
    const lead = risen.at(0);
    const others = risen.slice(1);
    if (!thread || !inner || !lead?.isConnected || settled === undefined) { stop(); return; }
    const rising = [lead, ...others.filter((element) => element.isConnected)];

    const progress = Math.min(1, (now - start) / 600);
    const remaining = 2 ** (-10 * progress);
    const leadSettled = lead.getBoundingClientRect().top - pushed - (raised.get(lead) ?? 0);
    const glide = Math.min(300, Math.max(0, (from ?? settled) - settled));
    const rise = Math.min(300, Math.max(glide, thread.getBoundingClientRect().bottom - leadSettled));

    pushed = glide * remaining;
    inner.style.transform = `translateY(${pushed}px)`;
    for (const element of raised.keys()) {
      if (!rising.includes(element)) element.style.removeProperty("transform");
    }
    raised.clear();
    const lift = (rise - glide) * remaining;
    for (const element of rising) {
      raised.set(element, lift);
      element.style.transform = `translateY(${lift}px)`;
    }

    if (progress < 1) frame = requestAnimationFrame(step);
    else stop();
  };

  frame = requestAnimationFrame(step);
}

export function riseSentMessage(threadRef: RefObject<HTMLElement | null>, innerRef: RefObject<HTMLElement | null>, statusLineRef: RefObject<HTMLElement | null>) {
  let sent: string | null = null;
  riseIntoPlace(threadRef, innerRef, (started) => {
    const bubble = [...innerRef.current?.querySelectorAll(".msg-user") ?? []].at(-1);
    const row = bubble?.closest<HTMLElement>("[data-message-id]");
    if (!bubble || !row) return null;
    if (started ? bubble.textContent !== sent : !row.dataset.messageId?.startsWith(LOCAL_PREFIX)) return null;
    sent = bubble.textContent;
    const status = statusLineRef.current;
    return { rising: status ? [row, status] : [row], fading: status };
  }, 500);
}

export function riseSteeredMessage(threadRef: RefObject<HTMLElement | null>, innerRef: RefObject<HTMLElement | null>) {
  const waiting = () => innerRef.current?.querySelector(".msg-steer-pending");
  const waitingBefore = waiting()?.childElementCount ?? 0;
  riseIntoPlace(threadRef, innerRef, () => {
    const steers = waiting();
    const label = steers?.lastElementChild;
    const steer = label?.previousElementSibling;
    if (!steers || steers.childElementCount <= waitingBefore || !(steer instanceof HTMLElement) || !(label instanceof HTMLElement)) return null;
    return { rising: [steer, label], fading: waitingBefore === 0 ? label : null };
  }, 3000);
}
