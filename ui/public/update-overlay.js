// The overlay a page shows while OpenResearch restarts into an update. The page that starts the
// restart draws it and saves a record of it; after the reload, the next build's index.html runs this
// file before its first paint and draws the same overlay from that record, so the swap never shows.
// The record and the overlay's look are a contract between builds: arc/desktop.md, "Keeping the
// window through an update". Nothing transpiles this file, so it uses no newer syntax than the bundle's.
(() => {
  const KEY = "orx:applying-update";
  const ID = "orx-update";
  // A record older than a restart can take is left from a page that never finished.
  const STALE_MS = 10 * 60 * 1000;
  const SPIN_MS = 800;
  const FADE_MS = 150;
  // Windows has no caption buttons of its own: the page draws them (WindowControls.tsx), and so,
  // over the page, does the overlay. ChromeMinimize, ChromeMaximize, ChromeRestore, ChromeClose.
  const CAPTIONS = "__ORX_WIN_TITLEBAR__" in window;
  const GLYPH = { minimize: "\uE921", maximize: "\uE922", restore: "\uE923", close: "\uE8BB" };
  /** @typedef {{ minimize: string, maximize: string, restore: string, close: string }} CaptionNames */
  /** @typedef {{ from: string, to: string, title: string, body: string, captions: CaptionNames | null }} UpdateRecord */
  // Their names, which the page sets in its language and the record carries to the next page.
  /** @type {CaptionNames | null} */
  let labels = null;

  /** @type {<Tag extends keyof HTMLElementTagNameMap>(parent: HTMLElement, tag: Tag, className: string) => HTMLElementTagNameMap[Tag]} */
  function child(parent, tag, className) {
    const node = document.createElement(tag);
    node.className = className;
    parent.appendChild(node);
    return node;
  }

  /** @param {string} name */
  function part(name) {
    const node = document.getElementById(`${ID}-${name}`);
    if (!node) throw new Error(`The update overlay has no ${name}`);
    return node;
  }

  function app() {
    return document.getElementById("root");
  }

  function create() {
    const root = document.createElement("div");
    root.id = ID;
    root.className = "fixed inset-0 z-1000 flex items-center justify-center p-5 bg-background motion-safe:transition-opacity motion-safe:duration-150 ease-standard";
    const card = child(root, "div", "w-120 max-w-full rounded-xl border border-border bg-background p-6 shadow-modal outline-none");
    card.id = `${ID}-dialog`;
    card.tabIndex = -1;
    card.setAttribute("role", "alertdialog");
    card.setAttribute("aria-modal", "true");
    card.setAttribute("aria-labelledby", `${ID}-title`);
    card.setAttribute("aria-describedby", `${ID}-body`);
    child(card, "h2", "m-0 text-xl font-medium text-text").id = `${ID}-title`;
    const line = child(card, "p", "m-0 mt-2 flex items-center gap-2 text-sm text-subtext");
    // Phased by the clock, so the spinner on the next page carries on where this one was.
    const spinner = child(line, "span", "spinner size-3.5 shrink-0 animate-[spin_0.8s_linear_infinite] rounded-full border-2 border-border border-t-subtext");
    spinner.id = `${ID}-spinner`;
    spinner.style.animationDelay = `${-(Date.now() % SPIN_MS)}ms`;
    child(line, "span", "min-w-0 break-words").id = `${ID}-body`;
    child(card, "div", "mt-4 empty:hidden").id = `${ID}-details`;
    child(card, "div", "mt-6 flex justify-end gap-2.5 empty:hidden").id = `${ID}-actions`;

    if (CAPTIONS) {
      const row = child(root, "div", "native-window-controls fixed end-0 top-0 flex");
      row.id = `${ID}-captions`;
      caption(row, "minimize", "hover:bg-panel");
      caption(row, "zoom", "hover:bg-panel");
      caption(row, "close", "hover:bg-accent-red hover:text-white");
    }
    document.body.appendChild(root);
    return root;
  }

  /** @type {(row: HTMLElement, message: string, hover: string) => void} */
  function caption(row, message, hover) {
    const button = child(row, "button", `inline-flex h-8 w-11.5 items-center justify-center text-xs text-text font-['Segoe_Fluent_Icons','Segoe_MDL2_Assets'] ${hover}`);
    button.type = "button";
    // Native caption buttons aren't in the Tab order.
    button.tabIndex = -1;
    button.setAttribute("data-titlebar", message);
    button.addEventListener("click", () => {
      window.ipc?.postMessage(`titlebar:${message}`);
    });
  }

  /** Names the caption buttons, and shows the maximize one as the window is. */
  function syncCaptions() {
    const row = document.getElementById(`${ID}-captions`);
    if (!row) return;
    row.hidden = !labels;
    if (!labels) return;
    const maximized = document.documentElement.hasAttribute("data-maximized");
    const buttons = [
      { message: "minimize", glyph: GLYPH.minimize, name: labels.minimize },
      { message: "zoom", glyph: maximized ? GLYPH.restore : GLYPH.maximize, name: maximized ? labels.restore : labels.maximize },
      { message: "close", glyph: GLYPH.close, name: labels.close },
    ];
    for (const { message, glyph, name } of buttons) {
      const button = row.querySelector(`button[data-titlebar="${message}"]`);
      if (!(button instanceof HTMLButtonElement)) continue;
      button.textContent = glyph;
      button.title = name;
      button.setAttribute("aria-label", name);
    }
  }

  /**
   * Draws `{ title, body, busy }`, fading in over the page when `fade` and nothing was showing.
   * @type {(state: { title: string, body: string, busy: boolean }, fade?: boolean) => HTMLElement}
   */
  function show(state, fade) {
    const shown = document.getElementById(ID);
    const root = shown ?? create();
    root.removeAttribute("data-leaving");
    part("title").textContent = state.title;
    part("body").textContent = state.body;
    part("spinner").hidden = !state.busy;
    part("dialog").setAttribute("aria-busy", state.busy ? "true" : "false");
    syncCaptions();
    const page = app();
    if (page) page.inert = true;
    if (!shown && fade) {
      root.classList.add("opacity-0");
      requestAnimationFrame(() => {
        requestAnimationFrame(() => {
          root.classList.remove("opacity-0");
        });
      });
    } else {
      root.classList.remove("opacity-0");
    }
    return root;
  }

  function hide() {
    const root = document.getElementById(ID);
    if (!root || root.hasAttribute("data-leaving")) return;
    root.setAttribute("data-leaving", "");
    root.classList.add("opacity-0");
    const page = app();
    if (page) page.inert = false;
    setTimeout(() => {
      if (root.hasAttribute("data-leaving")) root.remove();
    }, FADE_MS);
  }

  /** @type {(value: unknown) => value is Record<string, unknown>} */
  const isObject = (value) => typeof value === "object" && value !== null;

  /** @type {(value: unknown) => CaptionNames | null} */
  function captionNames(value) {
    if (!isObject(value)) return null;
    const { minimize, maximize, restore, close } = value;
    if (typeof minimize !== "string" || typeof maximize !== "string" || typeof restore !== "string" || typeof close !== "string") return null;
    return { minimize, maximize, restore, close };
  }

  /**
   * The record the restarting page saved, if it is recent.
   * @returns {UpdateRecord | null}
   */
  function pending() {
    try {
      /** @type {unknown} */
      const record = JSON.parse(sessionStorage.getItem(KEY) || "null");
      if (!isObject(record)) return null;
      const { from, to, title, body, captions, at } = record;
      if (typeof from !== "string" || typeof to !== "string" || typeof title !== "string" || typeof body !== "string") return null;
      if (typeof at === "number" && Date.now() - at < STALE_MS) return { from, to, title, body, captions: captionNames(captions) };
    } catch {}
    return null;
  }

  function clear() {
    try {
      sessionStorage.removeItem(KEY);
    } catch {}
  }

  window.orxUpdateOverlay = {
    /** Saves `{ from, to, title, body }` for the next page and fades the overlay in over this one. */
    begin({ from, to, title, body }) {
      try {
        sessionStorage.setItem(KEY, JSON.stringify({ from, to, title, body, captions: labels, at: Date.now() }));
      } catch {}
      show({ title, body, busy: true }, true);
    },
    pending,
    show,
    /** The overlay's button row, for the page to render into. */
    actions() {
      return document.getElementById(`${ID}-actions`);
    },
    /** The space under the body, for the page to render into. */
    details() {
      return document.getElementById(`${ID}-details`);
    },
    /** Forgets the record and fades the overlay out. */
    end() {
      clear();
      hide();
    },

    /** Sets `{ minimize, maximize, restore, close }`, the caption buttons' names, on Windows. */
    captions(names) {
      labels = names;
      syncCaptions();
    },
  };

  if (CAPTIONS) new MutationObserver(syncCaptions).observe(document.documentElement, { attributes: true, attributeFilter: ["data-maximized"] });

  const record = pending();
  if (record) {
    labels = record.captions;
    show({ title: record.title, body: record.body, busy: true }, false);
  }
  else clear();
})();
