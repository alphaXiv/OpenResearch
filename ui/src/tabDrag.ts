import { FOLD, mix, progressOf, reducedMotion, Sprung, type Box } from "./motion";
import { clamp, type DockTarget } from "./panelSplits";
import { isSwarmKey } from "./workspaceTabs";

const SLOP = 4;
const TEAR = 40;
const SCROLL_EDGE = 32;
const STRETCH = 0.5;
const SQUASH = 0.3;
const HANG = { x: 8, y: 6 };
const POINTER_SECONDS = 0.05;
const MAX_CARRY = 400;
const SLOWEST_STEP = 1 / 30;

const THROW = { ratio: 0.9, rate: 18 };
const SNAP = { ratio: 0.64, rate: 11 };
const LAND = { ratio: 1, rate: 20 };

type Point = { x: number; y: number };

export interface HeldTab {
  key: string;
  width: number;
  phase: "riding" | "free" | "landing";
  split: string;
  index: number;
}

export interface TabDragHost {
  hold: (held: HeldTab | null, drop: DockTarget | null) => void;
  find: (key: string, pointer: Point) => DockTarget | null;
  preview: (key: string, target: DockTarget | null) => void;
}

interface Rail {
  split: string;
  box: Box;
  settle: (left: number) => number;
  slot: (left: number) => number;
}

const contains = ({ left, top, right, bottom }: Box, { x, y }: Point) => x >= left && x < right && y >= top && y < bottom;

function railOf(strip: HTMLElement, key: string, width: number): Rail[] {
  const scroller = strip.querySelector<HTMLElement>(".tab-strip");
  const row = scroller?.querySelector<HTMLElement>("[data-tab-row]");
  const tools = row?.querySelector<HTMLElement>("[data-tabs-end]");
  if (!scroller || !row || !tools) return [];

  const { left, top, right, bottom } = strip.getBoundingClientRect();
  const shown = scroller.getBoundingClientRect();
  const { direction, paddingInlineStart } = getComputedStyle(row);
  const rtl = direction === "rtl";
  const rowBox = row.getBoundingClientRect();
  const lead = Number.parseFloat(paddingInlineStart);
  const start = rtl ? rowBox.right - lead : rowBox.left + lead;
  const along = (at: number) => rtl ? start - at - width : at - start;
  const back = (at: number) => rtl ? start - at - width : at + start;

  const others = [...row.querySelectorAll<HTMLElement>("[data-tab-key]")].filter((tab) => tab.dataset.tabKey !== key);
  const edges = [0];
  for (const tab of others) edges.push(edges[edges.length - 1] + tab.getBoundingClientRect().width);

  const pinned = others.filter((tab) => isSwarmKey(tab.dataset.tabKey ?? "")).length;
  const [first, last] = isSwarmKey(key) ? [0, pinned] : [pinned, others.length];
  const room = (rtl ? start - shown.left : shown.right - start) - tools.offsetWidth - width;
  const most = isSwarmKey(key) ? edges[last] : Math.max(edges[last], room);

  return [{
    split: strip.dataset.split ?? "",
    box: { left, top, right, bottom },
    settle: (at) => back(clamp(along(at), edges[first], most)),
    slot: (at) => {
      let index = first;
      while (index < last && along(at) >= (edges[index] + edges[index + 1]) / 2) index++;
      return index;
    },
  }];
}

class Flight {
  landing = false;
  aim: Point;
  shape = new Sprung(0);
  apart = new Sprung(0);

  private at: Point;
  private height: Sprung;
  private slip = { x: new Sprung(0), y: new Sprung(0) };
  private speed = { x: 0, y: 0 };
  private pointerSpeed = { x: 0, y: 0 };
  private line: number | null;
  private pulled = true;
  private released = false;
  private last = performance.now();

  constructor(private slot: DOMRect, private grab: Point, private pointer: Point, public split: string | null) {
    this.at = { x: slot.left, y: slot.top };
    this.aim = this.at;
    this.height = new Sprung(slot.height);
    this.line = slot.bottom;
  }

  release(home: string) {
    this.landing = true;
    this.released = true;
    if (this.split !== home) this.line = null;
  }

  get docked() {
    if (!this.landing) return this.split === null ? 0 : 1;
    const { top, bottom } = this.box;
    const { height } = this.slot;
    return clamp((Math.min(bottom, this.aim.y + height) - Math.max(top, this.aim.y)) / height, 0, 1);
  }

  get box(): Box {
    const { x, y } = this.at;
    const glued = this.line === null ? null : this.line - y;
    const height = glued !== null && (this.pulled || glued >= this.height.value) ? Math.max(0, glued) : this.height.value;
    return { left: x, top: y, right: x + this.slot.width, bottom: y + height };
  }

  get loose() {
    const line = this.landing ? this.aim.y + this.slot.height : this.line;
    return line === null ? 0 : clamp(Math.abs(this.box.bottom - line) / 3, 0, 1);
  }

  get landed() {
    const settled = [this.slip.x, this.slip.y].every(({ value, velocity }) => Math.abs(value) < 0.25 && Math.abs(velocity) < 10);
    return this.landing && settled && this.shape.value < 0.01 && this.apart.value < 0.01 && Math.abs(this.height.value - this.slot.height) < 0.25;
  }

  step(now: number, pointer: Point, rails: Rail[], home: DOMRect, still: boolean) {
    const elapsed = Math.max(0, now - this.last) / 1000;
    const seconds = Math.min(elapsed, SLOWEST_STEP);
    this.last = now;
    if (elapsed > 0) for (const axis of ["x", "y"] as const) {
      const sample = (pointer[axis] - this.pointer[axis]) / elapsed;
      this.pointerSpeed[axis] = sample + (this.pointerSpeed[axis] - sample) * Math.exp(-elapsed / POINTER_SECONDS);
    }
    this.pointer = pointer;

    const split = this.landing ? this.split : this.ride(rails);
    const changed = this.released || split !== this.split;
    this.released = false;
    this.split = split;
    this.pulled &&= !changed;

    const joined = this.line !== null;
    const { aim, speed, shape, apart, height, line } = this.goal(rails.find((rail) => rail.split === split), home);
    this.aim = aim;
    this.line = line;
    if (changed) {
      const relative = { x: this.speed.x - speed.x, y: this.speed.y - speed.y };
      const carried = Math.min(1, MAX_CARRY / Math.hypot(relative.x, relative.y));
      for (const axis of ["x", "y"] as const) {
        this.slip[axis].value = this.at[axis] - aim[axis];
        this.slip[axis].velocity = relative[axis] * carried;
      }
    }

    const spring = this.landing ? LAND : split === null ? SNAP : THROW;
    const goals = [[this.slip.x, 0, spring], [this.slip.y, 0, spring], [this.shape, shape, LAND], [this.apart, apart, LAND], [this.height, height, LAND]] as const;
    for (const [value, target, by] of goals) {
      if (still) value.land(target);
      else value.pull(target, by, seconds);
    }

    const at = { x: aim.x + this.slip.x.value, y: aim.y + this.slip.y.value };
    if (elapsed > 0) this.speed = { x: (at.x - this.at.x) / elapsed, y: (at.y - this.at.y) / elapsed };
    this.at = at;
    if (this.landing && !joined && line !== null && at.y + this.height.value < line - 0.5) this.line = null;
  }

  private ride(rails: Rail[]): string | null {
    const entered = rails.find(({ box }) => contains(box, this.pointer));
    if (entered) return entered.split;

    const box = rails.find(({ split }) => split === this.split)?.box;
    return box && contains({ ...box, top: box.top - TEAR, bottom: box.bottom + TEAR }, this.pointer) ? this.split : null;
  }

  private goal(rail: Rail | undefined, home: DOMRect) {
    const { x, y } = this.pointer;
    const { height } = this.slot;
    if (this.landing) {
      return { aim: { x: home.left, y: home.bottom - height }, speed: { x: 0, y: 0 }, shape: 0, apart: 0, height, line: home.bottom };
    }
    if (!rail) return { aim: { x: x + HANG.x, y: y + HANG.y }, speed: this.pointerSpeed, shape: 1, apart: 1, height: height - 2, line: null };

    const { top, bottom } = rail.box;
    const off = Math.min(0, y - top) + Math.max(0, y - bottom);
    const pull = Math.min(1, Math.abs(off) / TEAR);
    const pulled = off < 0 ? height - STRETCH * off : height * (1 - SQUASH * pull);
    const left = x - this.grab.x;
    const settled = rail.settle(left);
    return {
      aim: { x: settled, y: bottom - pulled },
      speed: { x: settled === left ? this.pointerSpeed.x : 0, y: 0 },
      shape: 0,
      apart: this.pulled ? pull : 0,
      height: pulled,
      line: bottom,
    };
  }
}

function liftTab(tab: HTMLElement, width: number): HTMLElement {
  const float = document.createElement("div");
  const face = tab.cloneNode(true);
  if (face instanceof HTMLElement) {
    for (const name of ["id", "data-tab-key"]) face.removeAttribute(name);
    face.classList.add("active");
  }
  const shadow = document.createElement("span");
  shadow.className = "tab-shadow";
  float.className = "tab-float";
  float.setAttribute("aria-hidden", "true");
  float.style.width = `${width}px`;
  float.append(shadow, face);
  document.body.append(float);
  return float;
}

const splitHolding = (part: Element | null | undefined) => part?.closest<HTMLElement>("[data-split]")?.dataset.split;

let settle: (() => void) | null = null;

export function startTabDrag(event: React.PointerEvent<HTMLElement>, host: TabDragHost): void {
  const { button, ctrlKey, pointerType, pointerId, target, currentTarget: root } = event;
  if (button !== 0 || ctrlKey || pointerType === "touch" || !(target instanceof Element) || target.closest(".tab-close")) return;
  const tab = target.closest<HTMLElement>("[data-tab-key]");
  const key = tab?.dataset.tabKey;
  const from = splitHolding(tab);
  if (!tab || key === undefined || from === undefined) return;

  const press = { x: event.clientX, y: event.clientY };
  const slot = tab.getBoundingClientRect();
  const rtl = getComputedStyle(tab).direction === "rtl";
  const origin = [...tab.parentElement?.querySelectorAll("[data-tab-key]") ?? []].indexOf(tab);
  const tabSelector = `[data-tab-key="${CSS.escape(key)}"]`;
  const bodySelector = `[data-tab-body="${CSS.escape(key)}"]`;

  let pointer = press;
  let held: HeldTab = { key, width: slot.width, phase: "riding", split: from, index: origin };
  let shownIn: string | null = from;
  let drag: { flight: Flight; float: HTMLElement } | null = null;
  let morph: { leaves: boolean; from: Box; origin: Box; clock: Animation } | null = null;
  let request = 0;

  const hold = (next: HeldTab, drop: DockTarget | null, box: Box, still: boolean) => {
    if (next.phase === held.phase && next.split === held.split && next.index === held.index) return;
    const pane = root.querySelector(bodySelector)?.getBoundingClientRect();
    held = next;
    host.hold(next, drop);

    const home = next.phase === "landing" ? splitHolding(root.querySelector(tabSelector)) : next.split;
    const showing = next.phase === "free" ? null : home ?? null;
    if (showing === shownIn) return;
    const leaves = showing === null;
    const opens = drop !== null && !("index" in drop);
    morph = still || opens || !leaves && shownIn !== null ? null
      : { leaves, from: leaves && pane ? pane : box, origin: box, clock: root.animate(null, FOLD) };
    shownIn = showing;
  };

  const scrollEdges = () => {
    const strip = root.querySelector<HTMLElement>(`[data-split="${CSS.escape(held.split)}"] .tab-strip`);
    if (!strip || strip.scrollWidth - strip.clientWidth <= 1) return;
    const { left, right } = strip.getBoundingClientRect();
    strip.scrollLeft -= Math.max(0, left + SCROLL_EDGE - pointer.x) / 4;
    strip.scrollLeft += Math.max(0, pointer.x - right + SCROLL_EDGE) / 4;
  };

  const drawView = (box: Box) => {
    const body = root.querySelector<HTMLElement>(bodySelector);
    const view = body?.querySelector<HTMLElement>(":scope > [data-tab-view]");
    if (!body || !view) return 0;
    const layers = body.querySelectorAll<HTMLElement>(":scope > [data-tab-frame]");
    const progress = morph ? progressOf(morph.clock) : 1;
    if (!morph || progress === 1) {
      morph = null;
      view.style.clipPath = shownIn === null ? "inset(50%)" : "";
      for (const layer of layers) layer.removeAttribute("style");
      return 0;
    }

    const { leaves, from: start, origin: { left, top } } = morph;
    const pane = body.getBoundingClientRect();
    const [across, down] = leaves ? [box.left - left, box.top - top] : [0, 0];
    const moved = { left: start.left + across, top: start.top + down, right: start.right + across, bottom: start.bottom + down };
    const frame = mix(moved, leaves ? box : pane, progress);
    const inset = [frame.top - pane.top, pane.right - frame.right, pane.bottom - frame.bottom, frame.left - pane.left].map((side) => `${side}px`).join(" ");

    view.style.clipPath = `inset(${inset} round var(--radius-md))`;
    for (const layer of layers) {
      layer.style.inset = inset;
      layer.style.setProperty("--cover", `${leaves ? progress ** 2 : 1 - Math.min(1, progress / 0.4)}`);
      layer.style.setProperty("--ring", `${leaves ? progress : 1 - Math.max(0, progress - 0.8) / 0.2}`);
    }
    return leaves ? progress : 0;
  };

  const pushTools = (box: Box, docked: number) => {
    for (const tools of root.querySelectorAll<HTMLElement>("[data-tabs-end]")) {
      const free = tools.parentElement?.getBoundingClientRect();
      if (!free) continue;
      const room = free.width - tools.offsetWidth;
      const share = splitHolding(tools) === shownIn ? docked : 0;
      const beyond = rtl ? clamp(box.left - free.right, -room, 0) : clamp(box.right - free.left, 0, room);
      tools.style.transition = share ? "none" : "";
      tools.style.transform = share && beyond ? `translateX(${beyond * share}px)` : "";
    }
  };

  const draw = ({ flight, float }: { flight: Flight; float: HTMLElement }) => {
    const { box, aim } = flight;
    const collapsed = drawView(box);
    pushTools(box, flight.docked);

    const snap = (at: number, to: number) => to + Math.trunc((at - to) * devicePixelRatio) / devicePixelRatio;
    const top = snap(box.top, aim.y);
    float.style.transform = `translate(${snap(box.left, aim.x)}px, ${top}px)`;
    float.style.height = `${snap(box.bottom, aim.y) - top}px`;
    float.style.setProperty("--round", `${Math.max(flight.shape.value, flight.loose)}`);
    float.style.setProperty("--shadow", `${flight.shape.value}`);
    float.style.setProperty("--apart", `${flight.apart.value}`);
    float.style.setProperty("--ring", `${Math.max(flight.apart.value, flight.loose) * (1 - collapsed)}`);
  };

  const frame = (now: number) => {
    const home = root.isConnected ? root.querySelector(tabSelector)?.getBoundingClientRect() : undefined;
    if (!drag || !home) {
      stop();
      return;
    }

    const { flight } = drag;
    const still = reducedMotion();
    const rails = [...root.querySelectorAll<HTMLElement>("[data-part=strip]")].flatMap((strip) => railOf(strip, key, slot.width));
    flight.step(now, pointer, rails, home, still);
    if (!flight.landing) {
      const rail = rails.find(({ split }) => split === flight.split);
      hold(rail ? { ...held, phase: "riding", split: rail.split, index: rail.slot(flight.aim.x) } : { ...held, phase: "free" }, null, flight.box, still);
      host.preview(key, rail ? null : host.find(key, pointer));
      if (rail) scrollEdges();
    }

    draw(drag);
    if (flight.landed) stop();
    else request = requestAnimationFrame(frame);
  };

  const begin = () => {
    settle?.();
    settle = stop;
    root.setPointerCapture(pointerId);
    drag = { flight: new Flight(slot, { x: press.x - slot.left, y: press.y - slot.top }, press, from), float: liftTab(tab, slot.width) };
    host.hold(held, null);

    const swallowClick = (click: MouseEvent) => click.stopPropagation();
    const releaseClick = () => setTimeout(() => window.removeEventListener("click", swallowClick, true));
    window.addEventListener("click", swallowClick, true);
    window.addEventListener("pointerup", releaseClick, { once: true });
    window.addEventListener("pointercancel", releaseClick, { once: true });
    frame(performance.now());
  };

  const letGo = () => {
    window.removeEventListener("pointermove", onPointerMove);
    window.removeEventListener("pointerup", onPointerUp);
    window.removeEventListener("pointercancel", onCancel);
    window.removeEventListener("keydown", onKeyDown, true);
  };

  const release = (dropped: boolean) => {
    letGo();
    if (!drag) return;

    const { phase, split, index } = held;
    const unmoved = phase === "riding" && split === from && index === origin;
    const target = !dropped || unmoved ? null : phase === "riding" ? { split, index } : host.find(key, pointer);
    drag.flight.release(target ? split : from);
    host.preview(key, null);
    hold({ ...held, phase: "landing" }, target, drag.flight.box, reducedMotion());
  };

  const stop = () => {
    letGo();
    cancelAnimationFrame(request);
    if (drag) pushTools(drag.flight.box, 0);
    drag?.float.remove();
    drag = null;
    settle = null;
    root.querySelector<HTMLElement>(`${bodySelector} > [data-tab-view]`)?.style.removeProperty("clip-path");
    host.preview(key, null);
    host.hold(null, null);
  };

  const onPointerMove = (move: PointerEvent) => {
    if (move.pointerId !== pointerId) return;
    pointer = { x: move.clientX, y: move.clientY };
    if (!drag && Math.hypot(pointer.x - press.x, pointer.y - press.y) >= SLOP) begin();
  };
  const onPointerUp = () => release(true);
  const onCancel = () => release(false);
  const onKeyDown = (key: KeyboardEvent) => {
    if (!drag || key.key !== "Escape") return;
    key.preventDefault();
    key.stopPropagation();
    release(false);
  };
  window.addEventListener("pointermove", onPointerMove);
  window.addEventListener("pointerup", onPointerUp);
  window.addEventListener("pointercancel", onCancel);
  window.addEventListener("keydown", onKeyDown, true);
}
