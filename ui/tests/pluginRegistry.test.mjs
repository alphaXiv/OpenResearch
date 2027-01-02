import test from "node:test";
import assert from "node:assert/strict";
import { createElement } from "react";
import {
  buildPluginCoreBlock,
  clearNotePlugins,
  dispatchPluginPaste,
  findPluginSidebarView,
  getNotePlugin,
  getPluginModals,
  getPluginMentionItems,
  getPluginNativeComponents,
  getPluginSlashItems,
  getPluginStarterComponents,
  getPluginWidgetRenderer,
  getRegisteredNotePlugins,
  preservePluginPendingBlocks,
  registerNotePlugin,
  renderPluginBlock,
  renderPluginInline,
  renderPluginWidget,
  subscribeNotePlugins,
  unregisterNotePlugin,
  wrapCanvasWithPluginOverlays,
} from "../src/notes/pluginRegistry.ts";
import {
  BUILTIN_NOTE_PLUGINS,
  CORE_BUILTIN_PLUGIN_IDS,
  ensureBuiltinNotePluginsRegistered,
  OFFICIAL_EXTENSION_CATALOG,
} from "../src/notes/plugins/index.ts";
import { buildCoreNativeBlock, getStarterComponents } from "../src/notes/widgetTypes.ts";

/** @param {unknown} v @returns {unknown} */
function unk(v) { return v; }

/** @type {import("../src/notes/pluginTypes.ts").NotePluginEditorBridge} */
const dummyEditor = {
  document: [],
  isEditable: true,
  updateBlock: () => {},
  insertBlocks: () => {},
  removeBlocks: () => {},
};

void test("Layer-0 kernel runs cleanly with empty plugin registry and notifies subscribers", () => {
  clearNotePlugins();
  assert.equal(getRegisteredNotePlugins().length, 0);
  assert.equal(getPluginWidgetRenderer("bug-ledger"), null);
  assert.equal(renderPluginBlock("chatEmbed", { block: { id: "b1", type: "chatEmbed", props: {} }, editor: dummyEditor }), null);
  assert.equal(renderPluginInline("paperCitation", { inlineContent: { type: "paperCitation", props: {} } }), null);
  assert.equal(getStarterComponents().length, 0);
  assert.equal(buildCoreNativeBlock("chat-embed"), null);

  let changes = 0;
  const unsub = subscribeNotePlugins(() => { changes += 1; });
  const unregisterL2 = registerNotePlugin({ id: "p-layer2", name: "L2", layer: 2 });
  const unregisterL1 = registerNotePlugin({ id: "p-layer1", name: "L1", layer: 1 });
  assert.deepEqual(unk(getRegisteredNotePlugins().map((p) => p.id)), ["p-layer1", "p-layer2"]);
  assert.equal(getNotePlugin("p-layer1")?.name, "L1");
  assert.equal(changes, 2);

  unregisterL1();
  assert.deepEqual(unk(getRegisteredNotePlugins().map((p) => p.id)), ["p-layer2"]);
  assert.equal(unregisterNotePlugin("p-layer2"), true);
  assert.equal(unregisterNotePlugin("missing"), false);
  unregisterL2();
  unsub();
  assert.equal(getRegisteredNotePlugins().length, 0);
});

void test("NotePlugin contract dispatches widgets, blocks, inline, slash, mentions, paste, views, modals, overlays, and 3-way merge", async () => {
  clearNotePlugins();
  /** @type {string[]} */
  const events = [];

  const unregister = registerNotePlugin({
    id: "demo-plugin",
    name: "Demo Domain Plugin",
    layer: 2,
    starterComponents: [
      {
        manifest: {
          id: "demo-widget",
          name: "Demo Widget",
          icon: "✨",
          description: "Contributed by plugin",
          version: "1.0.0",
          defaultProps: { count: 1 },
          updatedAt: 1,
        },
        code: "<div>demo</div>",
      },
    ],
    nativeComponents: [
      {
        id: "demo-native",
        blockType: "demoBlock",
        name: "Demo Native",
        icon: "🔌",
        slashCommand: "demo",
        badge: "Plugin",
        description: "Demo",
        keywords: ["demo"],
        defaultBlockProps: { title: "Default", active: true },
      },
    ],
    widgets: {
      "demo-widget": (ctx) => createElement("div", { "data-demo-widget": ctx.componentId }, typeof ctx.parsedProps.count === "number" ? String(ctx.parsedProps.count) : "0"),
    },
    blocks: {
      chatEmbed: (props) => createElement("div", { "data-chat": props.block.id }),
    },
    inlineContent: {
      paperCitation: (props) => createElement("span", { "data-paper": typeof props.inlineContent.props.paperId === "string" ? props.inlineContent.props.paperId : "" }),
    },
    slashItems: (ctx) => [
      {
        title: "/demo",
        subtext: "Demo plugin slash item",
        onItemClick: () => {
          events.push("slash");
          ctx.insertOrUpdateBlock({ type: "widget", props: { componentId: "demo-widget" } });
        },
      },
    ],
    mentionItems: (ctx) => [
      {
        title: `Ref:${ctx.query}`,
        onItemClick: () => events.push(`mention:${ctx.query}`),
      },
    ],
    onPaste: (ctx) => {
      if (!ctx.text.startsWith("demo://")) return false;
      events.push(`paste:${ctx.text}`);
      return true;
    },
    sidebarViews: [
      {
        id: "demo-gallery",
        label: "Demo Gallery",
        matchesNote: (n) => n.title === "Gallery",
        render: () => createElement("section", null, "gallery"),
      },
    ],
    modals: [
      {
        id: "demo-modal",
        label: "Demo Modal",
        render: () => createElement("div", null, "modal"),
      },
    ],
    canvasOverlays: [
      {
        id: "demo-overlay",
        wrapCanvas: (ctx) => createElement("div", { "data-overlay": "demo" }, ctx.children),
      },
    ],
    preservePendingBlocks: (_base, _draft, remote) => [...remote, { id: "merged-by-plugin", type: "paragraph" }],
  });

  try {
    assert.equal(getPluginStarterComponents().length, 1);
    assert.equal(getStarterComponents().length, 1);
    assert.equal(getPluginNativeComponents().length, 1);
    assert.deepEqual(buildCoreNativeBlock("demo-native", { title: "Custom" }), {
      type: "demoBlock",
      props: { title: "Custom", active: true },
    });
    assert.equal(buildPluginCoreBlock("missing"), null);

    const renderedWidget = renderPluginWidget({
      componentId: "demo-widget",
      block: { id: "w1", props: { componentId: "demo-widget", propsJson: '{"count":7}', widthPx: 0, heightPx: 0, collapsed: false, caption: "" } },
      editor: dummyEditor,
      editable: true,
      parsedProps: { count: 7 },
      patchWidgetProps: () => {},
      updateBlockProps: () => {},
    });
    assert.ok(renderedWidget);
    assert.ok(renderPluginBlock("chatEmbed", { block: { id: "c1", type: "chatEmbed", props: {} }, editor: dummyEditor }));
    assert.ok(renderPluginInline("paperCitation", { inlineContent: { type: "paperCitation", props: { paperId: "2401.00001" } } }));

    const slashes = getPluginSlashItems({ editor: dummyEditor, insertOrUpdateBlock: () => {}, components: [] });
    assert.equal(slashes.length, 1);
    slashes[0].onItemClick();

    const controller = new AbortController();
    const mentions = await getPluginMentionItems({
      query: "test",
      editor: dummyEditor,
      noteId: "n1",
      signal: controller.signal,
      insertInlineContent: () => {},
    });
    assert.equal(mentions.length, 1);
    mentions[0].onItemClick();

    /** @type {import("../src/notes/notesStore.ts").KnowledgeNote} */
    const sampleNote = { id: "n1", title: "Gallery", folderId: null, blocks: [], updatedAt: 1 };
    assert.equal(
      dispatchPluginPaste({ text: "demo://ok", editor: dummyEditor, note: sampleNote, editable: true, insertBlocksAtCursor: () => {} }),
      true,
    );
    assert.equal(
      dispatchPluginPaste({ text: "plain text", editor: dummyEditor, note: sampleNote, editable: true, insertBlocksAtCursor: () => {} }),
      false,
    );
    assert.equal(findPluginSidebarView(sampleNote)?.id, "demo-gallery");
    assert.equal(getPluginModals().length, 1);
    assert.ok(wrapCanvasWithPluginOverlays({
      note: sampleNote,
      editor: dummyEditor,
      editable: true,
      onAppendBlocks: () => {},
      children: createElement("main"),
    }));

    const merged = preservePluginPendingBlocks([], [], [{ id: "r1", type: "paragraph" }]);
    assert.deepEqual(unk(merged.map((b) => b.id)), ["r1", "merged-by-plugin"]);
    assert.deepEqual(unk(events), ["slash", "mention:test", "paste:demo://ok"]);
  } finally {
    unregister();
    ensureBuiltinNotePluginsRegistered();
    assert.ok(Array.isArray(BUILTIN_NOTE_PLUGINS));
  }
});

void test("BUILTIN_NOTE_PLUGINS keeps only core chat/paper built-in and supports dynamic .orxplugin hot-registration", () => {
  clearNotePlugins();
  assert.equal(getRegisteredNotePlugins().length, 0);

  ensureBuiltinNotePluginsRegistered();
  const ids = getRegisteredNotePlugins().map((p) => p.id);
  assert.deepEqual(unk(ids), ["chat", "paper"]);
  assert.equal(BUILTIN_NOTE_PLUGINS.length, 2);
  assert.equal(CORE_BUILTIN_PLUGIN_IDS.has("chat"), true);
  assert.equal(CORE_BUILTIN_PLUGIN_IDS.has("paper"), true);
  assert.equal(getPluginWidgetRenderer("bug-ledger"), null);
  assert.equal(getPluginWidgetRenderer("slidev"), null);
  assert.ok(getPluginWidgetRenderer("paper-list"));
  assert.ok(getPluginStarterComponents().some((c) => c.manifest.id === "paper-list"));
  assert.ok(getPluginNativeComponents().some((c) => c.id === "chat-embed"));
  assert.ok(getPluginNativeComponents().some((c) => c.id === "paper-reader"));
  assert.deepEqual(
    unk(OFFICIAL_EXTENSION_CATALOG.map((item) => item.id)),
    ["task-ledger", "slidev", "web-clip", "custom-widget"],
  );

  // Hot-register a dynamic extension plugin without bundling its source in core
  registerNotePlugin({
    id: "task-ledger",
    name: "task 列表",
    layer: 2,
    origin: "extension",
    widgets: {
      "bug-ledger": () => createElement("div", { "data-ext": "task-ledger" }),
    },
    starterComponents: [
      {
        manifest: {
          id: "bug-ledger",
          name: "task 列表",
          icon: "🐞",
          description: "Dynamic extension widget",
          slashCommand: "task-list",
          version: "2.0.0",
          defaultHeight: 460,
          defaultProps: { issues: [] },
          updatedAt: 1,
        },
        code: "<div>bug-ledger</div>",
      },
    ],
  });
  assert.ok(getPluginWidgetRenderer("bug-ledger"));
  assert.ok(getPluginStarterComponents().some((c) => c.manifest.id === "bug-ledger"));

  assert.equal(unregisterNotePlugin("task-ledger"), true);
  assert.equal(getPluginWidgetRenderer("bug-ledger"), null);

  clearNotePlugins();
  assert.equal(getRegisteredNotePlugins().length, 0);
  ensureBuiltinNotePluginsRegistered();
});
