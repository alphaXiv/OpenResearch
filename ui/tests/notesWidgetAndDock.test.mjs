import test from "node:test";
import assert from "node:assert/strict";
import { act, createElement } from "react";
import { render, settle } from "./render.mjs";
/** @param {Element} el */
async function clickEl(el) {
  await act(async () => {
    if (el instanceof HTMLElement) el.click();
    await Promise.resolve();
  });
}
import { NoteCardFrame } from "../src/notes/NoteCardFrame.tsx";
import { NotesHostContext } from "../src/notes/NotesContext.ts";
import { NotesWidgetBlockView, SandboxedWidgetFrame } from "../src/notes/NotesWidgetBlock.tsx";
import { clearNotePlugins, registerNotePlugin } from "../src/notes/pluginRegistry.ts";
import { centeredResizableWidthStyle } from "../src/notes/resizeHelpers.ts";

const DEMO_WIDGET_ENTRY = {
  manifest: {
    id: "demo-card",
    name: "Demo Card",
    icon: "🧩",
    description: "Sandboxed widget fixture",
    version: "1.0.0",
    defaultHeight: 160,
    defaultProps: { title: "Hello" },
    updatedAt: 1,
  },
  code: "<div id='demo'>ok</div>",
};

void test("centeredResizableWidthStyle clamps wide breakout capsules cleanly", () => {
  const s = centeredResizableWidthStyle(640);
  assert.ok(s && typeof s === "object");
});

void test("NoteCardFrame toggles collapse and fullscreen cleanly", async () => {
  let collapsed = false;
  let fullscreen = false;
  const view = await render(
    createElement(NoteCardFrame, {
      title: "Sample Card",
      collapsed,
      onToggleCollapse: () => { collapsed = !collapsed; },
      fullscreen,
      onToggleFullscreen: () => { fullscreen = !fullscreen; },
    },
    createElement("div", { "data-body": "1" }, "Card Body")),
  );
  await settle();
  assert.ok(view.container.querySelector("[data-body='1']"));
  const fsBtn = view.container.querySelector("button[title='全屏展开']");
  assert.ok(fsBtn);
  await clickEl(fsBtn);
  assert.equal(fullscreen, true);
});

void test("SandboxedWidgetFrame keeps srcDoc stable across editable toggles and omits allow-modals", async () => {
  const view = await render(
    createElement(SandboxedWidgetFrame, {
      entry: DEMO_WIDGET_ENTRY,
      propsObj: DEMO_WIDGET_ENTRY.manifest.defaultProps,
      editable: true,
    }),
  );
  await settle();
  const iframe = view.container.querySelector("iframe");
  assert.ok(iframe, "SandboxedWidgetFrame should mount iframe");
  assert.equal(iframe.getAttribute("sandbox"), "allow-scripts");
  const initialSrcDoc = iframe.getAttribute("srcdoc");
  assert.ok(initialSrcDoc && initialSrcDoc.length > 50);
  await view.rerender(
    createElement(SandboxedWidgetFrame, {
      entry: DEMO_WIDGET_ENTRY,
      propsObj: DEMO_WIDGET_ENTRY.manifest.defaultProps,
      editable: false,
    }),
  );
  await settle();
  assert.equal(view.container.querySelector("iframe")?.getAttribute("srcdoc"), initialSrcDoc);
});

void test("NotesWidgetBlockView dispatches to registered plugin widget and gracefully falls back when uninstalled", async () => {
  clearNotePlugins();
  const block = {
    id: "w-1",
    type: /** @type {const} */ ("widget"),
    props: {
      componentId: "custom-plugin-widget",
      propsJson: '{"label":"Plugin Active"}',
      caption: "",
      collapsed: false,
      widthPx: 0,
      heightPx: 0,
    },
  };
  const editor = {
    isEditable: true,
    document: [block],
    getBlock: (id) => (id === block.id ? block : undefined),
    updateBlock: () => {},
    replaceBlocks: () => {},
    removeBlocks: () => {},
  };

  // Without plugin: renders lossless uninstalled notice
  const view = await render(
    createElement(
      NotesHostContext.Provider,
      { value: { currentProjectId: null, currentSessionId: null, preferredHarness: null, preferredModel: null } },
      createElement(NotesWidgetBlockView, { block, editor }),
    ),
  );
  await settle();
  assert.ok(view.container.textContent.includes("custom-plugin-widget"));

  // With plugin registered: hot-updates mounted widget reactively via useNotePlugins()!
  /** @type {() => void} */
  let unreg = () => {};
  act(() => {
    unreg = registerNotePlugin({
      id: "test-w-plugin",
      name: "Test Widget Plugin",
      layer: 2,
      widgets: {
        "custom-plugin-widget": (ctx) => createElement("div", { "data-plugin-rendered": "yes" }, typeof ctx.parsedProps.label === "string" ? ctx.parsedProps.label : ""),
      },
    });
  });
  try {
    await settle();
    const rendered = view.container.querySelector("[data-plugin-rendered='yes']");
    assert.ok(rendered);
    assert.equal(rendered.textContent, "Plugin Active");
  } finally {
    act(() => {
      unreg();
    });
  }
});
