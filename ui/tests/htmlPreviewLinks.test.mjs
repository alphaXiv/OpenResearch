import assert from "node:assert/strict";
import test from "node:test";
import { act, createElement } from "react";
import { HtmlPreview } from "../src/components/HtmlPreview.tsx";
import { ChatImageScope, Md } from "../src/components/Md.tsx";
import { render, serve, settle } from "./render.mjs";

/** What the frame posts when a link in it is clicked; happy-dom runs no frame scripts. */
const post = (frame, href) => act(async () => {
  window.dispatchEvent(new MessageEvent("message", { data: { type: "orx-html-link", href }, source: frame.contentWindow }));
});

/** What a click inside `element` leaves the page with. */
function clickInto(t, element, { active = true } = {}) {
  Object.defineProperty(navigator, "userActivation", { value: { isActive: active }, configurable: true });
  Object.defineProperty(document, "activeElement", { get: () => element, configurable: true });
  t.after(() => {
    delete navigator.userActivation;
    delete document.activeElement;
  });
}

async function preview(onOpenLink) {
  const { container } = await render(createElement(HtmlPreview, {
    html: "<p>dashboard</p>", truncated: false, url: "/r/dash.html", name: "dash.html",
    resolveSrc: () => null, onOpenLink,
  }));
  await settle();
  return container.querySelector("iframe");
}

function captureWindowOpen(t) {
  const opened = [];
  const original = window.open;
  window.open = (url, target, features) => { opened.push([url, target, features]); return null; };
  t.after(() => { window.open = original; });
  return opened;
}

test("a relative link opens in the file pane and an external one in its own tab", async (t) => {
  const opened = captureWindowOpen(t);
  const files = [];
  const frame = await preview((href) => files.push(href));
  clickInto(t, frame);

  await post(frame, "../papers/p.pdf");
  await post(frame, "https://icml.cc/virtual/2026");
  await post(frame, "//neurips.cc/");
  await post(frame, "mailto:a@example.com");

  assert.deepEqual(files, ["../papers/p.pdf"]);
  assert.deepEqual(opened.map(([url]) => url), ["https://icml.cc/virtual/2026", "https://neurips.cc/", "mailto:a@example.com"]);
  assert.ok(opened.every(([, target, features]) => target === "_blank" && features.includes("noopener")));
});

test("other schemes and other frames are ignored", async (t) => {
  const opened = captureWindowOpen(t);
  const files = [];
  const frame = await preview((href) => files.push(href));
  clickInto(t, frame);

  await post(frame, "javascript:alert(1)");
  await post(frame, "file:///etc/passwd");
  await act(async () => {
    window.dispatchEvent(new MessageEvent("message", { data: { type: "orx-html-link", href: "p.pdf" }, source: window }));
  });

  assert.deepEqual(files, []);
  assert.deepEqual(opened, []);
});

test("a frame's script can't open links without a click in the frame", async (t) => {
  const opened = captureWindowOpen(t);
  const files = [];
  const frame = await preview((href) => files.push(href));
  const composer = document.body.appendChild(document.createElement("textarea"));
  t.after(() => composer.remove());

  clickInto(t, composer);
  await post(frame, "p.pdf");
  await post(frame, "https://example.com/");
  clickInto(t, frame, { active: false });
  await post(frame, "p.pdf");
  await post(frame, "https://example.com/");
  delete navigator.userActivation;
  await post(frame, "p.pdf");

  assert.deepEqual(files, []);
  assert.deepEqual(opened, []);
});

const chat = (src, onOpenFile) => createElement(ChatImageScope, { projectId: "p" }, createElement(Md, { text: `![dashboard](${src})`, onOpenFile }));

async function chatFigure(t, src, onOpenFile) {
  serve((path) => path.includes(".html") ? new Response("<p>dashboard</p>", { headers: { "content-type": "text/html" } }) : undefined);
  const view = await render(chat(src, onOpenFile));
  await settle();
  const frame = view.container.querySelector("iframe");
  clickInto(t, frame);
  return { ...view, frame };
}

for (const [src, opened] of [
  ["artifacts/reports/dash.html", ["artifacts/papers/p.pdf", "artifacts/notes.md"]],
  ["reports/dash.html", ["papers/p.pdf", "notes.md"]],
  ["/abs/reports/dash.html", ["/abs/papers/p.pdf", "/notes.md"]],
]) {
  test(`a link in a chat figure at ${src} resolves where the file pane would`, async (t) => {
    const files = [];
    const { frame } = await chatFigure(t, src, (path) => files.push(path));

    await post(frame, "../papers/p.pdf");
    await post(frame, "/notes.md");
    assert.deepEqual(files, opened);
  });
}

test("a chat figure keeps its frame when the chat passes a fresh callback", async (t) => {
  const files = [];
  const { frame, rerender } = await chatFigure(t, "artifacts/reports/dash.html", (path) => files.push(`old:${path}`));

  await rerender(chat("artifacts/reports/dash.html", (path) => files.push(`new:${path}`)));
  await settle();
  assert.equal(document.querySelector("iframe"), frame);
  await post(frame, "p.pdf");
  assert.deepEqual(files, ["new:artifacts/reports/p.pdf"]);
});

test("a chat figure's links open once the chat can open files", async (t) => {
  const files = [];
  const { frame, rerender } = await chatFigure(t, "artifacts/reports/dash.html", undefined);

  await rerender(chat("artifacts/reports/dash.html", (path) => files.push(path)));
  await settle();
  assert.equal(document.querySelector("iframe"), frame);
  await post(frame, "p.pdf");
  assert.deepEqual(files, ["artifacts/reports/p.pdf"]);
});
