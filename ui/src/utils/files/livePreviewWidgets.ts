import { WidgetType, type EditorView } from "@codemirror/view";
import { renderHealedKatex } from "./katexHealing";
import { isSafeLinkHref, LINK_CLASS_NAME, livePreviewConfig, type LivePreviewSlots } from "./livePreviewState";
import type { ImageCandidate } from "./markdownTarget";

export class KatexWidget extends WidgetType {
  readonly latex: string;
  readonly block: boolean;

  constructor(latex: string, block: boolean) {
    super();
    this.latex = latex;
    this.block = block;
  }

  override eq(other: KatexWidget) {
    return other.latex === this.latex && other.block === this.block;
  }

  override toDOM() {
    const element = document.createElement(this.block ? "div" : "span");
    element.className = this.block ? "cm-math-block block cursor-pointer py-[0.4em] text-center" : "cm-math-inline cursor-pointer";
    renderHealedKatex(this.latex, element, this.block);
    return element;
  }

  override ignoreEvent() {
    return false;
  }
}

class BulletWidget extends WidgetType {
  override eq() {
    return true;
  }

  override toDOM() {
    const span = document.createElement("span");
    span.className = "text-subtext";
    span.textContent = "•";
    return span;
  }
}

export const bulletWidget = new BulletWidget();

export class TaskCheckboxWidget extends WidgetType {
  readonly checked: boolean;
  readonly readOnly: boolean;

  constructor(checked: boolean, readOnly: boolean) {
    super();
    this.checked = checked;
    this.readOnly = readOnly;
  }

  override eq(other: TaskCheckboxWidget) {
    return other.checked === this.checked && other.readOnly === this.readOnly;
  }

  override toDOM(view: EditorView) {
    const input = document.createElement("input");
    input.type = "checkbox";
    input.className = "mr-[0.45rem] cursor-pointer align-middle accent-accent-blue disabled:cursor-default";
    input.checked = this.checked;
    input.disabled = this.readOnly;
    input.addEventListener("mousedown", (event) => {
      event.preventDefault();
      event.stopPropagation();
    });
    input.addEventListener("click", (event) => {
      event.preventDefault();
      event.stopPropagation();
      if (view.state.readOnly) return;
      const pos = view.posAtDOM(input);
      const current = view.state.sliceDoc(pos, pos + 3);
      if (current !== "[ ]" && current !== "[x]" && current !== "[X]") return;
      const next = current === "[ ]" ? "[x]" : "[ ]";
      const lineEnd = view.state.doc.lineAt(pos).to;
      view.focus();
      view.dispatch({
        changes: { from: pos, to: pos + 3, insert: next },
        selection: { anchor: lineEnd },
        userEvent: "input",
      });
    });
    return input;
  }

  override ignoreEvent() {
    return true;
  }
}

export class ImageWidget extends WidgetType {
  readonly src: string;
  readonly image: ImageCandidate;
  readonly alt: string;
  readonly block: boolean;
  readonly slots: LivePreviewSlots;

  constructor(src: string, image: ImageCandidate, alt: string, block: boolean, slots: LivePreviewSlots) {
    super();
    this.src = src;
    this.image = image;
    this.alt = alt;
    this.block = block;
    this.slots = slots;
  }

  override eq(other: ImageWidget) {
    return (
      other.src === this.src &&
      other.image.url === this.image.url &&
      other.alt === this.alt &&
      other.block === this.block
    );
  }

  override toDOM(view: EditorView) {
    const figure = document.createElement("figure");
    figure.className = `m-0 max-w-full py-2 ${this.block ? "block" : "inline-block"}`;
    this.slots.mount(figure, { kind: "image", src: this.src, image: this.image, alt: this.alt });
    figure.addEventListener("mousedown", (event) => {
      if (event.button !== 0 || view.state.readOnly) return;
      event.preventDefault();
      const pos = view.posAtDOM(figure);
      view.focus();
      view.dispatch({ selection: { anchor: pos }, scrollIntoView: true });
    });
    return figure;
  }

  override destroy(dom: HTMLElement) {
    this.slots.unmount(dom);
  }

  override ignoreEvent() {
    return true;
  }
}

export class CodeBlockWidget extends WidgetType {
  readonly code: string;
  readonly lang: string | null;
  readonly slots: LivePreviewSlots;

  constructor(code: string, lang: string | null, slots: LivePreviewSlots) {
    super();
    this.code = code;
    this.lang = lang;
    this.slots = slots;
  }

  override eq(other: CodeBlockWidget) {
    return other.code === this.code && other.lang === this.lang;
  }

  override toDOM() {
    const host = document.createElement("div");
    host.className = "py-1.5";
    this.slots.mount(host, { kind: "code", code: this.code, lang: this.lang });
    return host;
  }

  override destroy(dom: HTMLElement) {
    this.slots.unmount(dom);
  }

  override ignoreEvent() {
    return true;
  }
}

export class FileLinkWidget extends WidgetType {
  readonly href: string;
  readonly text: string;
  readonly slots: LivePreviewSlots;

  constructor(href: string, text: string, slots: LivePreviewSlots) {
    super();
    this.href = href;
    this.text = text;
    this.slots = slots;
  }

  override eq(other: FileLinkWidget) {
    return other.href === this.href && other.text === this.text;
  }

  override toDOM() {
    const host = document.createElement("span");
    this.slots.mount(host, { kind: "file", href: this.href, text: this.text });
    return host;
  }

  override destroy(dom: HTMLElement) {
    this.slots.unmount(dom);
  }

  override ignoreEvent() {
    return true;
  }
}

class SoftBreakWidget extends WidgetType {
  override eq() {
    return true;
  }

  override toDOM() {
    const space = document.createElement("span");
    space.textContent = " ";
    return space;
  }
}

export const softBreakWidget = new SoftBreakWidget();

export class NetworkImageLinkWidget extends WidgetType {
  readonly href: string;
  readonly label: string;

  constructor(href: string, label: string) {
    super();
    this.href = href;
    this.label = label;
  }

  override eq(other: NetworkImageLinkWidget) {
    return other.href === this.href && other.label === this.label;
  }

  override toDOM(view: EditorView) {
    const a = document.createElement("a");
    a.className = LINK_CLASS_NAME;
    if (isSafeLinkHref(this.href)) a.href = this.href;
    a.dataset.lpHref = this.href;
    a.title = this.href;
    a.textContent = this.label || this.href;
    a.addEventListener("click", (event) => {
      event.preventDefault();
      if (view.state.readOnly || event.metaKey || event.ctrlKey) {
        event.stopPropagation();
        view.state.facet(livePreviewConfig).onOpenLink?.(this.href);
        return;
      }
      const pos = view.posAtDOM(a);
      view.focus();
      view.dispatch({ selection: { anchor: pos }, scrollIntoView: true });
    });
    return a;
  }

  override ignoreEvent() {
    return true;
  }
}

class HorizontalRuleWidget extends WidgetType {
  override eq() {
    return true;
  }

  override toDOM() {
    const hr = document.createElement("hr");
    hr.className = "cm-lp-hr m-0 block w-full border-0 border-t border-border";
    return hr;
  }

  override ignoreEvent() {
    return false;
  }
}

export const horizontalRuleWidget = new HorizontalRuleWidget();
