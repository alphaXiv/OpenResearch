import assert from "node:assert/strict";
import { test } from "node:test";
import { act, createElement } from "react";
import { m } from "../src/paraglide/messages.js";
import { EmbeddedChatPane } from "../src/notes/plugins/chat/NotesChatEmbed.tsx";
import { extractPaperAcademicDigest } from "../src/notes/notesStore.ts";
import { PaperCardPluginView } from "../src/notes/plugins/paper/NotesPaperCard.tsx";
import { PaperOverview } from "../src/notes/plugins/paper/PaperOverview.tsx";
import { paperPlugin } from "../src/notes/plugins/paperPlugin.tsx";
import { press, render, serve, serveApp, settle } from "./render.mjs";

/**
 * @param {unknown} v
 * @returns {unknown}
 */
function unk(v) {
  return v;
}

void test("the paper overview shows the official lead once and preserves Markdown and mathematics", async () => {
  /** @param {string} markdown */
  const overview = (markdown) => createElement(PaperOverview, { markdown });
  const { container, rerender } = await render(overview([
    "> **AI 核心导读** — A short **summary**.",
    "",
    "**研究问题**",
    "- Why is $x$ important?",
    "",
    "**核心方法**",
    "- Test an alternative.",
    "",
    "---",
    "",
    "## Details",
    "Additional text.",
  ].join("\n")));
  assert.equal(container.querySelectorAll("article section").length, 1);
  assert.equal(container.textContent.split("summary").length, 2);
  assert.equal(container.querySelector("section strong").textContent, "summary");
  assert.equal(container.querySelectorAll("h3").length, 3);
  assert.ok(container.querySelector(".katex"));
  assert.match(container.textContent, /Additional text/);
  await rerender(overview("### Abstract\n\nPlain text with no generated lead."));
  assert.equal(container.querySelector("section"), null);
  assert.match(container.textContent, /Plain text/);
  assert.doesNotMatch(container.textContent, /summary/);
});

void test("saved extracts prefer the official overview to repeated background paragraphs", () => {
  const digest = extractPaperAcademicDigest([
    "> **AI 核心导读** — 压缩历史。保留关键信息。",
    "",
    "**研究问题**",
    "- 历史过长。",
    "",
    "**核心方法**",
    "- 选择相关条目。",
    "",
    "**实验结果**",
    "- 测试输入更短。",
    "",
    "---",
    "## 问题背景",
    "无关的公式 $$x_i$$",
  ].join("\n"), "Example");
  assert.deepEqual(digest, {
    summary: "压缩历史。保留关键信息。",
    task: "压缩历史。",
    problem: "历史过长。",
    method: "选择相关条目。",
    results: "测试输入更短。",
  });
});

void test("paper chat selection supports prompts, streaming replies and ranges spanning both without button text", async (t) => {
  serveApp({
    "GET /api/chat/sessions/chat_reader/messages": () => ({
      messages: [
        { id: "q", role: "user", parts: [{ type: "text", text: "What changed?" }] },
        { id: "a", role: "assistant", parts: [{ type: "text", text: "Only the **scope** changed." }] },
      ],
      activeLeafId: null,
    }),
    "GET /api/harnesses": () => ({ harnesses: [] }),
    "GET /api/chat/sessions": () => ({ sessions: [] }),
  });
  /** @type {string[]} */
  const excerpts = [];
  const { container } = await render(createElement(EmbeddedChatPane, {
    sessionId: "chat_reader",
    projectId: "project1",
    heightPx: 320,
    editable: true,
    initialBusy: true,
    onExtractMarkdown: (value) => excerpts.push(value),
    onStartSideBranch: () => Promise.resolve(),
  }));
  await settle();
  const pane = container.querySelector(".orx-chat-embed-transcript");
  assert.ok(pane);
  const bodies = pane.querySelectorAll("[data-embed-message-body]");
  assert.equal(bodies.length, 2);
  t.mock.method(pane, "getBoundingClientRect", () => new DOMRect(20, 100, 500, 320));
  t.mock.method(Range.prototype, "getClientRects", () => [new DOMRect(40, 156, 72, 18)]);
  /**
   * @param {Node} a
   * @param {Node} b
   */
  const select = async (a, b) => {
    await act(() => {
      const range = document.createRange();
      range.setStartBefore(a);
      range.setEndAfter(b);
      const sel = window.getSelection();
      assert.ok(sel);
      sel.removeAllRanges();
      sel.addRange(range);
      document.dispatchEvent(new Event("selectionchange"));
      return Promise.resolve();
    });
    return document.querySelector(`[role="group"][aria-label="${m.chat_panel_selected_chat_text()}"]`);
  };
  const toolbar = await select(bodies[0], bodies[0]);
  assert.equal(toolbar?.querySelectorAll("button").length, 3);
  await press("Escape");
  assert.equal(toolbar.isConnected, false);
  const answer = await select(bodies[1], bodies[1]);
  assert.ok(answer);
  const across = await select(bodies[0], bodies[1]);
  assert.ok(across);
  const extractBtn = across.querySelector("button:last-child");
  assert.ok(extractBtn instanceof HTMLElement);
  await act(() => {
    extractBtn.click();
    return Promise.resolve();
  });
  assert.deepEqual(unk(excerpts), ["What changed?\n\nOnly the **scope** changed."]);
  assert.equal(across.isConnected, false);
});

void test("PaperCardPluginView and paper-list widget use frameless top chrome, direct /pdf links, and fullscreen quick-ask", async () => {
  serve((path) => {
    if (path.startsWith("/__notes/paper-overview")) {
      return {
        ok: true,
        paperId: "2410.24221",
        source: "overview_zh",
        zhTitle: "三维几何代理重建",
        markdown: "> **AI 核心导读** — 单帧 RGB-D 重建。\n\n## 方法\n几何代理。",
      };
    }
    if (path.startsWith("/__notes/paper-pdf")) {
      return new Response("%PDF-1.4", { status: 200 });
    }
    return {};
  });

  const { container } = await render(
    createElement(PaperCardPluginView, {
      block: {
        id: "card-1",
        type: "paperCard",
        props: {
          paperId: "2410.24221",
          title: "ProxyRecon",
          zhTitle: "",
          authors: "",
          url: "https://www.alphaxiv.org/abs/2410.24221",
          pdfUrlCache: "",
          collapsed: false,
          activeTab: "ai",
          paperViewMode: "pdf",
          aiOverviewCache: "",
          aiOverviewSource: "",
          fullTextCache: "",
          userNote: "",
          chatSessionId: "",
          chatProjectId: "",
          widthPx: 0,
          heightPx: 420,
        },
      },
      editor: {
        document: [],
        isEditable: true,
        updateBlock() {},
        insertBlocks() {},
        removeBlocks() {},
      },
    }),
  );
  await settle();

  // Frameless outer shell (no double boxed card chrome!)
  const card = container.querySelector('[data-paper-card-id="2410.24221"]');
  assert.ok(card);
  assert.equal(card.getAttribute("data-paper-frameless"), "true");
  assert.doesNotMatch(card.className, /\brounded-xl\b/);
  assert.doesNotMatch(container.textContent, /Copy2AI/i);

  // Direct alphaXiv /pdf link and floating 问 OpenResearch trigger are rendered.
  const pdfHref = container.querySelector("[data-paper-open-alphaxiv-pdf]")?.getAttribute("href");
  assert.equal(pdfHref, "https://www.alphaxiv.org/pdf/2410.24221");
  assert.ok(container.querySelector("[data-paper-quick-ask-trigger]"));

  // Toggle Fullscreen -> floating 问 OpenResearch trigger stays accessible inside Fullscreen overlay!
  const fsBtn = container.querySelector('button[aria-label="全屏展开"]');
  assert.ok(fsBtn instanceof HTMLElement);
  await act(() => {
    fsBtn.click();
    return Promise.resolve();
  });
  assert.ok(document.body.querySelector("[data-paper-quick-ask-trigger]"));

  // Verify paper-list widget host also uses frameless top chrome (no outer NoteCardFrame border box).
  const widgetRenderer = paperPlugin.widgets?.["paper-list"];
  assert.ok(widgetRenderer);
  const { container: listContainer } = await render(
    createElement(() =>
      widgetRenderer({
        componentId: "paper-list",
        block: {
          id: "w-paper-1",
          props: {
            componentId: "paper-list",
            propsJson: JSON.stringify({ items: [] }),
            widthPx: 0,
            heightPx: 0,
            collapsed: false,
            caption: "",
          },
        },
        editor: {
          document: [],
          isEditable: true,
          updateBlock() {},
          insertBlocks() {},
          removeBlocks() {},
        },
        editable: true,
        parsedProps: { items: [] },
        patchWidgetProps() {},
        updateBlockProps() {},
      }),
    ),
  );
  await settle();
  const framelessList = listContainer.querySelector('[data-paper-list-frameless="true"]');
  assert.ok(framelessList);
  assert.doesNotMatch(framelessList.className, /\bborder-border\b/);
});
