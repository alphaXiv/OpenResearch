import { savedSwitch } from "./savedSwitch";

export const FOLD = { duration: 250, easing: "cubic-bezier(0.35, 0.35, 0, 1)" };

const FRAME = 1000 / 60;

const system = matchMedia("(prefers-reduced-motion: reduce)");

export const useAnimations = savedSwitch("orx:animations", true, (on) => {
  const apply = () => document.documentElement.toggleAttribute("data-reduced-motion", !on || system.matches);
  system.onchange = apply;
  apply();
});

export const reducedMotion = () => document.documentElement.hasAttribute("data-reduced-motion");

export function holdUntilDrawn() {
  const starting = document.getAnimations().filter(({ pending, playState }) => pending && playState === "running");
  for (const animation of starting) animation.pause();

  requestAnimationFrame(() => requestAnimationFrame(() => {
    for (const animation of starting) {
      if (animation.playState !== "paused") continue;
      animation.currentTime = FRAME;
      animation.play();
    }
  }));
}

export const progressOf = (clock: Animation | null) => clock?.effect?.getComputedTiming().progress ?? 1;

export interface Box {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

export function mix(from: Box, to: Box, progress: number): Box {
  const at = (side: keyof Box) => from[side] + (to[side] - from[side]) * progress;
  return { left: at("left"), top: at("top"), right: at("right"), bottom: at("bottom") };
}

interface Spring {
  ratio: number;
  rate: number;
}

export class Sprung {
  velocity = 0;

  constructor(public value: number) {}

  land(target: number) {
    this.value = target;
    this.velocity = 0;
  }

  pull(target: number, { ratio, rate }: Spring, seconds: number) {
    const offset = this.value - target;
    const decay = Math.exp(-ratio * rate * seconds);
    if (ratio === 1) {
      const swing = this.velocity + rate * offset;
      const at = offset + swing * seconds;
      this.value = target + decay * at;
      this.velocity = decay * (swing - rate * at);
      return;
    }

    const damped = rate * Math.sqrt(1 - ratio * ratio);
    const swing = (this.velocity + ratio * rate * offset) / damped;
    const cosine = Math.cos(damped * seconds);
    const sine = Math.sin(damped * seconds);
    this.value = target + decay * (offset * cosine + swing * sine);
    this.velocity = decay * ((swing * damped - ratio * rate * offset) * cosine - (offset * damped + ratio * rate * swing) * sine);
  }
}
