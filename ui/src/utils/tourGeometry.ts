import { useCallback, useEffect, useRef, useState } from "react";

export type Bounds = { x: number; y: number; width: number; height: number } | null;

export type TourAnchor = "above" | "below" | "left" | "right";

export function useTourBounds(selectors: string[]): Bounds {
  const [tracker, setTracker] = useState<null | Tracker>(null);
  const [, setRerender] = useState({});
  tracker?.setTracked(selectors);
  const mountSelectors = useRef(selectors);
  useEffect(() => {
    const instance = new Tracker(() => setRerender({}));
    instance.setTracked(mountSelectors.current);
    setTracker(instance);
    return () => instance.dispose();
  }, []);
  return tracker?.bounds ?? null;
}

class Tracker {
  selectors = new Set<string>();
  elements = new Set<Element>();
  onSizeChange = () => this.#onSizeChange();
  resizeObs = new ResizeObserver(this.onSizeChange);
  mutationObs = new MutationObserver((list) => this.onMutation(list));
  bounds: Bounds = null;

  constructor(public onBoundsChange: () => void) {
    window.addEventListener("resize", this.onSizeChange);
    document.addEventListener("scroll", this.onSizeChange, true);
    this.mutationObs.observe(document.body, { childList: true, subtree: true });
  }

  dispose() {
    this.resizeObs.disconnect();
    this.mutationObs.disconnect();
    window.removeEventListener("resize", this.onSizeChange);
    document.removeEventListener("scroll", this.onSizeChange, true);
  }

  setTracked(selectors: string[]) {
    const set = new Set(selectors);
    const newItems = [...set].filter((s) => !this.selectors.has(s));
    const oldItems = [...this.selectors].filter((s) => !set.has(s));
    let changed = false;
    if (newItems.length > 0) {
      const selector = newItems.map((t) => `[data-onboarding="${t}"]`).join(",");
      const matches = document.body.querySelectorAll(selector);
      matches.forEach((el) => {
        this.elements.add(el);
        this.resizeObs.observe(el);
      });
      changed ||= matches.length > 0;
    }
    if (oldItems.length > 0) {
      const selector = oldItems.map((t) => `[data-onboarding="${t}"]`).join(",");
      const matches = document.body.querySelectorAll(selector);
      matches.forEach((el) => {
        this.elements.delete(el);
        this.resizeObs.unobserve(el);
      });
      changed ||= matches.length > 0;
    }
    if (changed) this.#computeBounds();
    this.selectors = set;
  }

  #onSizeChange() {
    const hash = this.#hashBounds();
    this.#computeBounds();
    if (hash !== this.#hashBounds()) this.onBoundsChange();
  }

  #computeBounds() {
    if (this.elements.size === 0) {
      this.bounds = null;
      return;
    }
    const rects = Array.from(this.elements, (el) => el.getBoundingClientRect()).filter(
      (x) => x.width > 0 && x.height > 0,
    );
    if (rects.length === 0) {
      this.bounds = null;
      return;
    }
    const minX = Math.min(...rects.map((r) => r.left));
    const minY = Math.min(...rects.map((r) => r.top));
    const maxX = Math.max(...rects.map((r) => r.right));
    const maxY = Math.max(...rects.map((r) => r.bottom));
    this.bounds = { x: minX, y: minY, width: maxX - minX, height: maxY - minY };
  }

  #hashBounds() {
    return this.bounds
      ? [this.bounds.x, this.bounds.y, this.bounds.width, this.bounds.height].join(",")
      : "null";
  }

  onMutation(mutations: MutationRecord[]) {
    if (this.selectors.size === 0) return;
    const selector = Array.from(this.selectors, (t) => `[data-onboarding="${t}"]`).join(",");
    let changed = false;
    for (const mutation of mutations) {
      for (const node of mutation.addedNodes) {
        if (node instanceof Element) {
          if (node.matches(selector)) {
            this.elements.add(node);
            this.resizeObs.observe(node);
            changed = true;
          }
          node.querySelectorAll(selector).forEach((el) => {
            this.elements.add(el);
            this.resizeObs.observe(el);
            changed = true;
          });
        }
      }
      for (const node of mutation.removedNodes) {
        if (node instanceof Element) {
          if (node.matches(selector)) {
            this.elements.delete(node);
            this.resizeObs.unobserve(node);
            changed = true;
          }
          node.querySelectorAll(selector).forEach((el) => {
            this.elements.delete(el);
            this.resizeObs.unobserve(el);
            changed = true;
          });
        }
      }
    }
    if (changed) this.#onSizeChange();
  }
}

export function useMeasure() {
  const [offsetWidth, setWidth] = useState(0);
  const [offsetHeight, setHeight] = useState(0);

  const ref = useCallback((element: HTMLElement | null) => {
    if (!element) return undefined;
    const cb = () => {
      setWidth(element.offsetWidth);
      setHeight(element.offsetHeight);
    };

    const resizeObserver = new ResizeObserver(cb);
    const mutationObserver = new MutationObserver(cb);

    resizeObserver.observe(element);
    mutationObserver.observe(element, {
      childList: true,
      subtree: true,
      characterData: true,
      attributes: true,
    });

    cb();

    return () => {
      resizeObserver.disconnect();
      mutationObserver.disconnect();
    };
  }, []);

  return { ref, offsetWidth, offsetHeight };
}

const VIEWPORT_GAP = 8;

export function usePopoverPosition(
  target: {
    x: number;
    y: number;
    width: number;
    height: number;
    anchor: TourAnchor;
    distance: number;
  } | null,
  measure: { offsetWidth: number; offsetHeight: number },
) {
  const { offsetWidth: width, offsetHeight: height } = measure;
  const [{ viewHeight, viewWidth }, setView] = useState({ viewWidth: 0, viewHeight: 0 });

  useEffect(() => {
    function cb() {
      setView({ viewWidth: window.innerWidth, viewHeight: window.innerHeight });
    }
    window.addEventListener("resize", cb);
    cb();
    return () => window.removeEventListener("resize", cb);
  }, []);

  let x = 0;
  let y = 0;
  let arrowAdjustment = 0;

  if (target) {
    const { distance } = target;

    switch (target.anchor) {
      case "left":
        x = target.x - width - distance;
        y = target.y + target.height / 2 - height / 2;
        break;
      case "right":
        x = target.x + target.width + distance;
        y = target.y + target.height / 2 - height / 2;
        break;
      case "below":
        x = target.x + target.width / 2 - width / 2;
        y = target.y + target.height + distance;
        break;
      case "above":
        x = target.x + target.width / 2 - width / 2;
        y = target.y - height - distance;
        break;
    }

    const unclampedX = x;
    const unclampedY = y;
    x = Math.min(Math.max(x, VIEWPORT_GAP), viewWidth - width - VIEWPORT_GAP);
    y = Math.min(Math.max(y, VIEWPORT_GAP), viewHeight - height - VIEWPORT_GAP);

    arrowAdjustment =
      target.anchor === "left" || target.anchor === "right" ? unclampedY - y : unclampedX - x;
  }

  return { x, y, arrowAdjustment };
}
