import assert from "node:assert/strict";
import { test } from "node:test";
import { toast } from "sonner";

if (!globalThis.IS_REACT_ACT_ENVIRONMENT) {
  await import("./register.mjs");
}

const { act, createElement } = await import("react");
const { render, serve, settle, type, press } = await import("./render.mjs");
const { FastPaperPdfViewer, detectCurrentPdfPageInStage, resolvePdfSelectionInStage } =
  await import("../src/notes/plugins/paper/FastPaperPdfViewer.tsx");
const { default: PaperListPane } = await import("../src/notes/plugins/paper/PaperListPane.tsx");
const { PaperReaderSidebar } = await import("../src/notes/plugins/paper/PaperCitationSystem.tsx");
const { PaperQuickAskWidget, dispatchPaperQuickAsk } =
  await import("../src/notes/plugins/paper/PaperQuickAskWidget.tsx");
const { addPaperAnnotation, loadPaperAnnotations, loadPaperReadingProgress, savePaperReadingProgress } =
  await import("../src/notes/plugins/paper/paperReaderState.ts");
const { NotesHostContext } = await import("../src/notes/NotesContext");

/**
 * @param {unknown} v
 * @returns {unknown}
 */
function unk(v) {
  return v;
}

/**
 * @param {unknown} val
 * @returns {Record<string, unknown>}
 */
function asObj(val) {
  assert.ok(val && typeof val === "object" && !Array.isArray(val));
  /** @type {Record<string, unknown>} */
  const out = {};
  for (const [k, v] of Object.entries(val)) out[k] = v;
  return out;
}

/**
 * @param {Element | null | undefined} el
 * @returns {HTMLElement}
 */
function asHtml(el) {
  assert.ok(el instanceof HTMLElement);
  return el;
}

/** @param {() => void} fn */
function actSync(fn) {
  return act(() => {
    fn();
    return Promise.resolve();
  });
}

function createFakePdfDom() {
  return createElement(
    "div",
    { role: "document", className: "pdf-scroller" },
    createElement(
      "div",
      { className: "pdfViewer" },
      createElement(
        "div",
        { className: "page", "data-page-number": "1" },
        createElement("div", { className: "textLayer" }, createElement("span", null, "Introduction text on page one.")),
      ),
      createElement(
        "div",
        { className: "page", "data-page-number": "7" },
        createElement(
          "div",
          { className: "textLayer" },
          createElement("span", { "data-test-page7-span": "true" }, "Proxy geometry bridges synthetic depth and real policy execution."),
        ),
      ),
    ),
  );
}

void test("FastPaperPdfViewer switches seamlessly between local PDF.js and keep-alive alphaXiv /pdf reader with timeout fallback and refresh", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  serve((path) => {
    if (path.startsWith("/__notes/paper-pdf")) return new Response("%PDF-1.4", { status: 200 });
    return {};
  });

  const modes = [];
  const { container, rerender } = await render(
    createElement(FastPaperPdfViewer, {
      paperId: "2410.24221v2",
      title: "ProxyRecon",
      onReaderModeChange: (m) => modes.push(m),
      renderLocalPdf: () => createFakePdfDom(),
    }),
  );
  await settle();

  const root = container.querySelector("[data-fast-paper-pdf]");
  assert.equal(root.getAttribute("data-fast-paper-pdf"), "2410.24221");
  assert.equal(root.getAttribute("data-paper-pdf-reader-mode"), "local");

  // Direct "/pdf" external action is present right in the toolbar.
  const externalPdfLink = container.querySelector("[data-paper-alphaxiv-pdf-external]");
  assert.ok(externalPdfLink);
  assert.equal(externalPdfLink.getAttribute("href"), "https://www.alphaxiv.org/pdf/2410.24221");

  // Switch to alphaXiv online annotation PDF reader.
  const tabs = [...container.querySelectorAll('[role="tab"]')];
  const alphaTab = asHtml(tabs.find((btn) => btn.textContent.includes("alphaXiv 批注")));
  act(() => {
    alphaTab.click();
  });

  assert.deepEqual(modes, ["alphaxiv"]);
  assert.equal(root.getAttribute("data-paper-pdf-reader-mode"), "alphaxiv");
  const frame = asHtml(container.querySelector("iframe[data-paper-alphaxiv-pdf-frame]"));
  assert.equal(frame.getAttribute("src"), "https://www.alphaxiv.org/pdf/2410.24221");
  assert.equal(frame.dataset.paperId, "2410.24221");
  assert.ok(container.querySelector("[data-paper-alphaxiv-pdf-loading]"));

  // Timeout fallback reveals the iframe and shows the fallback external-open banner.
  act(() => {
    t.mock.timers.tick(3000);
  });
  assert.equal(container.querySelector("[data-paper-alphaxiv-pdf-loading]"), null);
  assert.ok(container.querySelector("[data-paper-alphaxiv-pdf-fallback-banner]"));

  // Switching back to local PDF keeps the alphaXiv iframe alive (hidden) without destroying it.
  const localTab = asHtml(
    [...container.querySelectorAll('[role="tab"]')].find((btn) =>
      btn.textContent.includes("本地极速 PDF"),
    ),
  );
  await actSync(() => localTab.click());
  const keptFrame = container.querySelector("iframe[data-paper-alphaxiv-pdf-frame]");
  assert.equal(keptFrame, frame);
  assert.equal(asHtml(container.querySelector('[data-paper-pdf-stage="alphaxiv"]')).hidden, true);

  // Switching back to alphaXiv reuses the exact same mounted iframe; clicking 刷新 remounts cleanly.
  await actSync(() => alphaTab.click());
  assert.equal(container.querySelector("iframe[data-paper-alphaxiv-pdf-frame]"), frame);
  const reloadBtn = asHtml(container.querySelector("[data-paper-alphaxiv-pdf-reload]"));
  await actSync(() => reloadBtn.click());
  const refreshedFrame = asHtml(container.querySelector("iframe[data-paper-alphaxiv-pdf-frame]"));
  assert.notEqual(refreshedFrame, frame);
  assert.equal(refreshedFrame.getAttribute("src"), "https://www.alphaxiv.org/pdf/2410.24221");

  await actSync(() => { refreshedFrame.dispatchEvent(new Event("load")); });
  await actSync(() => { t.mock.timers.tick(3000); });
  assert.equal(container.querySelector("[data-paper-alphaxiv-pdf-loading]"), null);
  assert.equal(container.querySelector("[data-paper-alphaxiv-pdf-fallback-banner]"), null);

  // Rapid paper switch replaces iframe dataset/src with zero stale paperId leak.
  await rerender(
    createElement(FastPaperPdfViewer, {
      paperId: "2501.09999",
      title: "NextPaper",
      defaultReaderMode: "alphaxiv",
      renderLocalPdf: () => createFakePdfDom(),
    }),
  );
  const nextFrame = asHtml(container.querySelector("iframe[data-paper-alphaxiv-pdf-frame]"));
  assert.equal(nextFrame.dataset.paperId, "2501.09999");
  assert.equal(nextFrame.getAttribute("src"), "https://www.alphaxiv.org/pdf/2501.09999");
});

void test("a PDF attached to a note uses the local reader without arXiv controls or requests", async () => {
  const asset = "/__notes/assets/asset_123456_demo.pdf";
  /** @param {string} pdfAssetUrl */
  const viewer = (pdfAssetUrl) => createElement(FastPaperPdfViewer, {
    paperId: "",
    pdfAssetUrl,
    title: "Thesis",
    defaultReaderMode: "alphaxiv",
    renderLocalPdf: ({ url }) => createElement("div", { "data-local-url": url }),
  });
  const { container, rerender } = await render(viewer(asset));
  assert.equal(asHtml(container.querySelector("[data-local-url]")).dataset.localUrl, asset);
  assert.equal(container.querySelector("[data-paper-alphaxiv-pdf-external]"), null);
  assert.equal(container.querySelector("iframe"), null);
  assert.deepEqual([...container.querySelectorAll("a")].map((a) => a.getAttribute("href")), [asset]);
  for (const url of ["https://example.org/file.pdf", "/__notes/assets/asset_../file.pdf", "/__notes/assets/asset_123.svg"]) {
    await rerender(viewer(url));
    assert.equal(container.querySelector("[data-local-url]"), null);
    assert.equal(container.querySelector("iframe"), null);
  }
});

void test("FastPaperPdfViewer tracks textLayer selection + page number and dispatches [p.X] > quote ask & excerpt actions", async (t) => {
  serve(() => ({}));
  const asked = [];
  const excerpted = [];

  const { container } = await render(
    createElement(FastPaperPdfViewer, {
      paperId: "2410.24221",
      title: "ProxyRecon",
      onAskSelection: (sel) => asked.push(sel),
      onExcerptSelection: (sel) => excerpted.push(sel),
      renderLocalPdf: () => createFakePdfDom(),
    }),
  );
  await settle();

  const stage = container.querySelector('[data-paper-pdf-stage="local"]');
  assert.ok(stage);
  assert.deepEqual(detectCurrentPdfPageInStage(stage), { page: 1, totalPages: 2 });

  // Select text inside page 7's `.textLayer`.
  const span = container.querySelector("[data-test-page7-span]");
  assert.ok(span);
  const selection = window.getSelection();
  selection.removeAllRanges();
  const range = document.createRange();
  range.selectNodeContents(span);
  selection.addRange(range);

  const resolved = resolvePdfSelectionInStage(stage, selection, 1);
  assert.equal(resolved.page, 7);
  assert.equal(resolved.text, "Proxy geometry bridges synthetic depth and real policy execution.");

  await actSync(() => {
    stage.dispatchEvent(new MouseEvent("mouseup", { bubbles: true }));
  });

  const bar = container.querySelector("[data-pdf-selection-bar]");
  assert.ok(bar, "floating PDF selection action bar should appear on mouseup");
  assert.equal(container.querySelector("[data-pdf-selection-page]").textContent, "[p.7]");

  t.mock.method(navigator.clipboard, "writeText", () => Promise.reject(new Error("Clipboard denied")));
  const count = toast.getToasts().length;
  await actSync(() => asHtml(container.querySelector("[data-pdf-selection-copy]")).click());
  assert.deepEqual(toast.getToasts().slice(count).map((item) => asObj(item).type), ["error"]);
  assert.ok(container.querySelector("[data-pdf-selection-bar]"), "the selection remains available to retry or excerpt");

  // Click "摘录进笔记"
  const excerptBtn = asHtml(container.querySelector("[data-pdf-selection-excerpt]"));
  assert.match(excerptBtn.textContent, /摘录进笔记/);
  await actSync(() => excerptBtn.click());
  assert.deepEqual(excerpted, [
    {
      text: "Proxy geometry bridges synthetic depth and real policy execution.",
      page: 7,
    },
  ]);
  assert.equal(container.querySelector("[data-pdf-selection-bar]"), null);

  // Re-select and click "选中提问"
  const range2 = document.createRange();
  range2.selectNodeContents(span);
  selection.addRange(range2);
  await actSync(() => {
    stage.dispatchEvent(new MouseEvent("mouseup", { bubbles: true }));
  });
  const askBtn = asHtml(container.querySelector("[data-pdf-selection-ask]"));
  assert.match(askBtn.textContent, /选中提问/);
  await actSync(() => askBtn.click());
  assert.deepEqual(asked, [
    {
      text: "Proxy geometry bridges synthetic depth and real policy execution.",
      page: 7,
    },
  ]);
});

void test("PaperListPane honors heightPx cleanly and guards against stale overview race on rapid paper rebinding", async () => {
  /** @type {(value: unknown) => void} */
  let resolveSlowPaperA = () => {};
  const paperAPromise = new Promise((resolve) => {
    resolveSlowPaperA = resolve;
  });

  serve((path) => {
    if (path.includes("paper-overview?id=2401.11111")) {
      return paperAPromise;
    }
    if (path.includes("paper-overview?id=2402.22222")) {
      return {
        ok: true,
        paperId: "2402.22222",
        source: "overview_zh",
        zhTitle: "论文 B 的最新中文标题",
        markdown: "## 任务\n论文 B 的导读内容。",
        overviewUrl: "https://www.alphaxiv.org/zh/overview/2402.22222",
        absUrl: "https://www.alphaxiv.org/zh/abs/2402.22222",
      };
    }
    if (path.startsWith("/__notes/paper-pdf")) {
      return new Response("%PDF-1.4", { status: 200 });
    }
    return {};
  });

  /** @type {Array<{ id: string; parentId: string | null; kind: "folder" | "paper"; title: string; paperId?: string; status?: string; overviewCache?: string }>} */
  let items = [
    { id: "root", parentId: null, kind: "folder", title: "具身智能专题" },
    {
      id: "item-1",
      parentId: "root",
      kind: "paper",
      title: "Paper A",
      paperId: "2401.11111",
      status: "在读",
    },
  ];

  /** @param {number} heightPx */
  const makeElement = (heightPx) =>
    createElement(
      NotesHostContext.Provider,
      { value: { currentNoteId: "note-test", currentProjectId: "proj-1" } },
      createElement(PaperListPane, {
        data: { items },
        editable: true,
        dark: false,
        filters: {},
        onResetFilters() {},
        createRequest: null,
        onConsumeCreate() {},
        updateItems(updater) {
          items = updater(items);
        },
        layoutKey: "orx:test-paper-layout",
        heightPx,
      }),
    );

  const { container, rerender } = await render(makeElement(640));
  await settle();

  // Height resize parity: heightPx=640 sets custom CSS height variables with zero 340px min-height overflow trap.
  const panesRoot = container.querySelector("[data-paper-list-panes]");
  assert.equal(panesRoot.getAttribute("data-paper-custom-height"), "640");
  const grid = asHtml(container.querySelector(".bug-ledger-grid"));
  assert.equal(grid.style.getPropertyValue("--paper-pane-h"), "640px");
  assert.ok(container.querySelector("[data-paper-open-alphaxiv-pdf]"));

  // Resetting heightPx=0 returns cleanly to auto-height mode.
  await rerender(makeElement(0));
  assert.equal(panesRoot.getAttribute("data-paper-custom-height"), null);
  assert.equal(grid.style.getPropertyValue("--paper-pane-h"), "");

  // Rebind `item-1` inline from 2401.11111 -> 2402.22222 BEFORE 2401.11111's slow fetch resolves.
  const editBindBtn = asHtml(container.querySelector('button[aria-label="编辑 arXiv 编号或 PDF 链接"]'));
  await actSync(() => editBindBtn.click());
  const bindInput = container.querySelector('input[aria-label="绑定 arXiv 或 PDF 链接"]');
  assert.ok(bindInput);
  await type(bindInput, "2402.22222");
  await press("Enter", bindInput);
  await rerender(makeElement(640));
  await settle();

  // Paper B's overview landed.
  const itemAfterB = items.find((entry) => entry.id === "item-1");
  assert.ok(itemAfterB);
  assert.equal(itemAfterB.paperId, "2402.22222");
  assert.match(itemAfterB.overviewCache ?? "", /论文 B 的导读内容/);

  // Now resolve the stale slow fetch for Paper A (2401.11111): it MUST NOT overwrite Paper B!
  await actSync(() => {
    resolveSlowPaperA({
      ok: true,
      paperId: "2401.11111",
      source: "overview_zh",
      zhTitle: "过期的论文 A 标题",
      markdown: "## 任务\n过期论文 A 的旧内容，绝不能覆盖 B！",
      overviewUrl: "https://www.alphaxiv.org/zh/overview/2401.11111",
      absUrl: "https://www.alphaxiv.org/zh/abs/2401.11111",
    });
  });
  await settle();

  const itemAfterA = items.find((entry) => entry.id === "item-1");
  assert.ok(itemAfterA);
  assert.match(itemAfterA.overviewCache ?? "", /论文 B 的导读内容/);
  assert.doesNotMatch(itemAfterA.overviewCache ?? "", /过期论文 A/);
  assert.doesNotMatch(container.textContent, /过期的论文 A 标题/);
});

void test("PaperReaderSidebar never duplicates PDF canvas, reports full-text errors explicitly, and jumps on annotation click", async () => {
  localStorage.clear();
  addPaperAnnotation("2410.24221", {
    id: "ann-jump-1",
    page: 7,
    quote: "Proxy geometry bridges synthetic depth.",
    note: "重点机制",
    color: "blue",
  });
  savePaperReadingProgress("2410.24221", { page: 4, totalPages: 10 });

  let failFullText = true;
  serve((path) => {
    if (path.includes("fulltext=1")) {
      if (failFullText) {
        return new Response(JSON.stringify({ ok: false, error: "Upstream 502 timeout" }), {
          status: 502,
          headers: { "content-type": "application/json" },
        });
      }
      return {
        ok: true,
        paperId: "2410.24221",
        pdfUrl: "https://pdfs.assets.alphaxiv.org/2410.24221v1.pdf",
        fullTextMarkdown: "## Method\nRecovered full text body.",
      };
    }
    if (path.startsWith("/__notes/paper-overview")) {
      return {
        ok: true,
        paperId: "2410.24221",
        source: "overview_zh",
        zhTitle: "三维几何代理重建",
        markdown: "## 任务\n三维重建\n## 方法\n几何代理",
        overviewUrl: "https://www.alphaxiv.org/zh/overview/2410.24221",
        absUrl: "https://www.alphaxiv.org/zh/abs/2410.24221",
      };
    }
    if (path.startsWith("/__notes/paper-pdf")) {
      return new Response("%PDF-1.4", { status: 200 });
    }
    return {};
  });

  /** @type {Array<{ page: number; id: string }>} */
  const jumped = [];
  const { container } = await render(
    createElement(PaperReaderSidebar, {
      paper: {
        paperId: "2410.24221",
        title: "ProxyRecon",
        url: "https://www.alphaxiv.org/zh/abs/2410.24221",
      },
      editable: true,
      onClose() {},
      onInsertBlocks() {},
      onJumpToAnnotation(ann) {
        jumped.push({ page: ann.page, id: ann.id });
      },
    }),
  );
  await settle();

  // Direct external link must open /pdf/{id}, and sidebar NEVER mounts a duplicate PDF canvas.
  const pdfExternal = container.querySelector("[data-paper-open-alphaxiv-pdf]");
  assert.ok(pdfExternal);
  assert.equal(pdfExternal.getAttribute("href"), "https://www.alphaxiv.org/pdf/2410.24221");
  assert.equal(container.querySelector("[data-fast-paper-pdf]"), null);
  assert.equal(container.querySelector("iframe"), null);

  // Switch to 导读/全文 -> 全文文本
  const fullTextModeTab = asHtml(
    [...container.querySelectorAll('[role="tab"]')].find((b) =>
      b.textContent.trim() === "全文文本",
    ),
  );
  await actSync(() => fullTextModeTab.click());
  await settle();

  // Must surface the specific error instead of claiming full text is absent.
  assert.match(container.textContent, /拉取论文纯文本失败（Upstream 502 timeout）/);
  assert.doesNotMatch(container.textContent, /暂未提供该篇论文的纯文本原文/);

  // Retry succeeds and renders the full text.
  failFullText = false;
  const retryBtn = asHtml(
    [...container.querySelectorAll("button")].find((b) =>
      b.textContent.includes("重试拉取"),
    ),
  );
  await actSync(() => retryBtn.click());
  await settle();
  assert.match(container.textContent, /Recovered full text body\./);

  // Switch to 批注汇总: displays reading progress and jumps back to page 7 on click!
  const annTab = asHtml(
    [...container.querySelectorAll('[role="tab"]')].find((b) =>
      b.textContent.includes("批注汇总"),
    ),
  );
  await actSync(() => annTab.click());
  assert.match(container.textContent, /第 4 \/ 10 页/);
  const jumpBtn = asHtml(container.querySelector('[data-paper-annotation-jump="ann-jump-1"]'));
  await actSync(() => jumpBtn.click());
  assert.deepEqual(jumped, [{ page: 7, id: "ann-jump-1" }]);
  assert.equal(container.querySelector("[data-fast-paper-pdf]"), null);
});

void test("paper list dividers follow RTL, ignore other pointers, and discard cancelled drags", async (t) => {
  t.mock.method(
    Element.prototype,
    "getBoundingClientRect",
    /** @this {Element} */
    function () {
      if (this.classList.contains("bug-ledger-grid")) return new DOMRect(0, 0, 1000, 500);
      return new DOMRect(0, 0, 0, 0);
    },
  );
  const cases = [
    { Pane: PaperListPane, selector: "data-paper-list-divider" },
  ];
  for (const { Pane, selector } of cases) {
    const key = `rtl:${selector}`;
    const view = await render(createElement(Pane, {
      data: {}, editable: true, dark: false, filters: {}, createRequest: null, layoutKey: key,
      onResetFilters() {}, onConsumeCreate() {}, updateItems() {}, updateIssues() {},
    }));
    const divider = asHtml(view.container.querySelector(`[${selector}="left"]`));
    const grid = asHtml(divider.closest(".bug-ledger-grid"));
    grid.style.direction = "rtl";
    divider.style.direction = "rtl";
    divider.setPointerCapture = () => {};
    divider.hasPointerCapture = () => false;
    const leftWidth = () => parseFloat(grid.style.getPropertyValue("--bug-ledger-left"));
    const before = leftWidth();
    await press("ArrowLeft", divider);
    assert.equal(unk(leftWidth()), before + 16);
    const stored = localStorage.getItem(key);
    /**
     * @param {string} name
     * @param {number} x
     * @param {number} id
     */
    const send = (name, x, id) => actSync(() => {
      divider.dispatchEvent(new PointerEvent(name, {
        bubbles: true, pointerId: id, isPrimary: id === 1, button: 0, clientX: x,
      }));
    });
    await send("pointerdown", 500, 1);
    await send("pointermove", 450, 1);
    assert.equal(unk(leftWidth()), before + 66);
    await send("pointerup", 450, 2);
    assert.equal(unk(localStorage.getItem(key)), stored);
    await send("pointercancel", 450, 1);
    assert.equal(unk(leftWidth()), before + 16);
    assert.equal(unk(localStorage.getItem(key)), stored);
    await view.unmount();
  }
});

void test("FastPaperPdfViewer toolbar supports zoom, page jump, keyword search, 1-click highlight + inline note, and progress persistence", async (t) => {
  localStorage.clear();
  serve(() => ({}));

  const { container } = await render(
    createElement(FastPaperPdfViewer, {
      paperId: "2410.24221",
      title: "ProxyRecon",
      renderLocalPdf: () => createFakePdfDom(),
    }),
  );
  await settle();

  // Zoom controls: - / 100% / + / 适宽
  const zoomIn = asHtml(container.querySelector("[data-pdf-zoom-in]"));
  const zoomOut = asHtml(container.querySelector("[data-pdf-zoom-out]"));
  const zoomPct = asHtml(container.querySelector("[data-pdf-zoom-pct]"));
  const fitWidth = asHtml(container.querySelector("[data-pdf-fit-width]"));
  assert.equal(zoomPct.textContent, "100%");
  await actSync(() => zoomIn.click());
  assert.equal(zoomPct.textContent, "115%");
  await actSync(() => zoomOut.click());
  assert.equal(zoomPct.textContent, "100%");
  await actSync(() => zoomIn.click());
  await actSync(() => fitWidth.click());
  assert.equal(zoomPct.textContent, "100%");

  // Page jump persists reading progress.
  const pageInput = asHtml(container.querySelector("[data-pdf-page-input]"));
  await type(pageInput, "7");
  const form = pageInput.closest("form");
  assert.ok(form);
  await actSync(() => { form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
  assert.equal(container.querySelector("[data-pdf-current-page]")?.getAttribute("data-pdf-current-page"), "7");
  assert.equal(loadPaperReadingProgress("2410.24221")?.page, 7);

  // In-document keyword search finds textLayer matches and jumps to page.
  const searchToggle = asHtml(container.querySelector("[data-pdf-search-toggle]"));
  await actSync(() => searchToggle.click());
  const searchInput = asHtml(container.querySelector("[data-pdf-search-input]"));
  await type(searchInput, "Proxy geometry");
  assert.equal(container.querySelector("[data-pdf-search-count]")?.textContent, "1 / 1");

  // Select text on page 7 with mock geometry near top edge -> popover places BELOW with zero overlap.
  const stage = asHtml(container.querySelector('[data-paper-pdf-stage="local"]'));
  const span = asHtml(container.querySelector("[data-test-page7-span]"));
  t.mock.method(stage, "getBoundingClientRect", () => new DOMRect(0, 0, 620, 480));
  t.mock.method(Range.prototype, "getBoundingClientRect", () => new DOMRect(60, 20, 240, 20));
  const selection = window.getSelection();
  assert.ok(selection);
  selection.removeAllRanges();
  const range = document.createRange();
  range.selectNodeContents(span);
  selection.addRange(range);

  const snap = resolvePdfSelectionInStage(stage, selection, 7);
  assert.ok(snap);
  assert.equal(snap.placeBelow, true);
  assert.equal(snap.overlapsSelection, false);
  assert.equal(snap.collidesTopBar, false);

  await actSync(() => { stage.dispatchEvent(new MouseEvent("mouseup", { bubbles: true })); });
  const bar = asHtml(container.querySelector("[data-pdf-selection-bar]"));
  assert.equal(bar.getAttribute("data-pdf-selection-place"), "below");

  // 1-click blue highlight persists immediately.
  const blueHighlightBtn = asHtml(container.querySelector('[data-pdf-highlight-color="blue"]'));
  await actSync(() => blueHighlightBtn.click());
  assert.equal(loadPaperAnnotations("2410.24221").length, 1);
  assert.equal(loadPaperAnnotations("2410.24221")[0]?.color, "blue");

  // Re-select and add inline annotation note.
  const range2 = document.createRange();
  range2.selectNodeContents(span);
  selection.addRange(range2);
  await actSync(() => { stage.dispatchEvent(new MouseEvent("mouseup", { bubbles: true })); });
  await actSync(() => asHtml(container.querySelector("[data-pdf-selection-annotate]")).click());
  const noteInput = asHtml(container.querySelector("[data-pdf-selection-note-input]"));
  await type(noteInput, "验证零样本泛化关键");
  await actSync(() => asHtml(container.querySelector("[data-pdf-selection-note-save]")).click());
  assert.equal(loadPaperAnnotations("2410.24221").length, 2);
  assert.equal(loadPaperAnnotations("2410.24221")[0]?.note, "验证零样本泛化关键");

  // Open non-duplicating companion drawer: never spawns a second PDF viewer!
  await actSync(() => asHtml(container.querySelector("[data-pdf-annotations-toggle]")).click());
  const drawer = asHtml(container.querySelector("[data-pdf-companion-drawer]"));
  assert.match(drawer.textContent, /验证零样本泛化关键/);
  assert.equal(drawer.querySelector("[data-fast-paper-pdf]"), null);
  assert.equal(drawer.querySelector("iframe"), null);
});

void test("PaperQuickAskWidget renders bottom-right trigger, presets, and dispatches reliably without hanging", async () => {
  /** @type {Array<{ sid: string; prompt: string }>} */
  const sentCalls = [];
  const sentRes = await dispatchPaperQuickAsk({
    payload: {
      paperTitle: "ProxyRecon",
      arxivId: "2410.24221",
      currentPage: 5,
      selectedExcerpt: "Depth alignment reduces drift.",
      overviewSnippet: "三维代理重建。",
      question: "核心贡献是什么？",
    },
    projectId: "proj-1",
    createSession: () => Promise.resolve({ id: "chat_new", projectId: "proj-1" }),
    sendChatMessage: (sid, prompt) => {
      sentCalls.push({ sid, prompt });
      return Promise.resolve({ ok: true });
    },
  });
  assert.equal(sentRes.status, "sent");
  assert.equal(sentRes.sessionId, "chat_new");
  assert.equal(sentCalls.length, 1);
  assert.match(sentCalls[0].prompt, /arXiv：2410\.24221/);
  assert.match(sentCalls[0].prompt, /\[p\.5\] > Depth alignment reduces drift\./);

  // When no session/project is bound, immediately falls back to clean clipboard copy (never hangs).
  /** @type {string[]} */
  const copiedTexts = [];
  const fallbackRes = await dispatchPaperQuickAsk({
    payload: { paperTitle: "ProxyRecon", arxivId: "2410.24221", question: "有哪些局限性？" },
    copyFallback: (text) => {
      copiedTexts.push(text);
      return Promise.resolve(true);
    },
  });
  assert.equal(fallbackRes.status, "copied");
  assert.equal(copiedTexts.length, 1);
  assert.match(copiedTexts[0], /有哪些局限性？/);

  // Hanging send hits bounded timeout and falls back cleanly instead of blocking 20s.
  const timedOutRes = await dispatchPaperQuickAsk({
    payload: { paperTitle: "ProxyRecon", question: "超时测试" },
    sessionId: "chat_stuck",
    timeoutMs: 20,
    sendChatMessage: () => new Promise(() => {}),
    copyFallback: () => Promise.resolve(true),
  });
  assert.equal(timedOutRes.status, "copied");
  assert.match(timedOutRes.message, /超时/);

  // Render widget and verify all 4 preset chips + live dispatch confirmation.
  /** @type {Array<Record<string, unknown>>} */
  const dispatched = [];
  const { container } = await render(
    createElement(PaperQuickAskWidget, {
      paperTitle: "ProxyRecon",
      arxivId: "2410.24221",
      currentPage: 3,
      selectedExcerpt: { text: "Key equation for pose alignment.", page: 3 },
      onDispatchOverride: (payload) => {
        dispatched.push(asObj(payload));
        return Promise.resolve({ status: "sent", message: "已发送到 OpenResearch 对话", prompt: payload.question, sessionId: "chat_1" });
      },
    }),
  );

  const trigger = asHtml(container.querySelector("[data-paper-quick-ask-trigger]"));
  assert.match(trigger.textContent, /问 OpenResearch/);
  await actSync(() => trigger.click());

  const chips = [...container.querySelectorAll("[data-paper-quick-ask-chip]")].map((el) => el.textContent);
  assert.deepEqual(unk(chips), ["核心贡献", "方法与公式", "实验基线对比", "局限性"]);

  const methodChip = asHtml(container.querySelector('[data-paper-quick-ask-chip="methods"]'));
  await actSync(() => methodChip.click());
  await settle();
  assert.equal(dispatched.length, 1);
  assert.equal(dispatched[0].arxivId, "2410.24221");
  assert.equal(dispatched[0].currentPage, 3);
  assert.equal(dispatched[0].selectedExcerpt, "Key equation for pose alignment.");
  assert.equal(container.querySelector("[data-paper-quick-ask-status]")?.getAttribute("data-paper-quick-ask-status"), "sent");
});

void test("PaperListPane uses '复制链接' instead of 'Copy2AI' and links directly to alphaXiv /pdf", async () => {
  serve((path) => {
    if (path.startsWith("/__notes/paper-overview")) {
      return { ok: true, paperId: "2410.24221", source: "overview_zh", zhTitle: "代理重建", markdown: "## 摘要\n测试导读" };
    }
    return {};
  });
  const items = [
    { id: "root", parentId: null, kind: "folder", title: "三维重建专题" },
    { id: "p1", parentId: "root", kind: "paper", title: "ProxyRecon", paperId: "2410.24221", status: "在读" },
  ];
  const { container } = await render(
    createElement(PaperListPane, {
      data: { items },
      editable: true,
      dark: false,
      filters: {},
      onResetFilters() {},
      createRequest: null,
      onConsumeCreate() {},
      updateItems() {},
      layoutKey: "orx:test-copy-link",
    }),
  );
  await settle();

  assert.doesNotMatch(container.textContent, /Copy2AI/i);
  const copyBtn = asHtml(container.querySelector("[data-paper-copy-link]"));
  assert.match(copyBtn.textContent, /复制链接/);
  const pdfLink = asHtml(container.querySelector("[data-paper-open-alphaxiv-pdf]"));
  assert.equal(pdfLink.getAttribute("href"), "https://www.alphaxiv.org/pdf/2410.24221");
  assert.ok(container.querySelector("[data-paper-quick-ask-trigger]"));
});
