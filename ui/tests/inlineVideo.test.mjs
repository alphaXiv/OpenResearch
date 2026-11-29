import assert from "node:assert/strict";
import test from "node:test";
import { act, createElement } from "react";
import { ArtifactMarkdown } from "../src/components/ArtifactsTab.tsx";
import { ChatImageScope, Md } from "../src/components/Md.tsx";
import { render } from "./render.mjs";

test("chat renders a named, non-preloading player with scoped local candidates", async () => {
  const { container } = await render(createElement(ChatImageScope, { projectId: "p", sessionId: "s" },
    createElement(Md, { text: "![Robot rollout](artifacts/robot%20run.MP4?sessionId=wrong)" })));
  const video = container.querySelector('video[aria-label="Robot rollout"]');
  assert.ok(video);
  assert.equal(video.getAttribute("preload"), "none");
  assert.ok(container.querySelector('[role="group"][aria-label="Robot rollout"]'));
  assert.ok(container.querySelector('button[aria-label="Play"]'));
  assert.ok(!video.hasAttribute("autoplay"));
  const urls = [...video.querySelectorAll("source")].map(source => new URL(source.src));
  assert.equal(urls[0].searchParams.get("path"), "robot run.MP4");
  assert.equal(urls[1].searchParams.get("sessionId"), "s");
  assert.ok(urls.every(url => url.origin === window.location.origin));
  await act(() => video.querySelector("source").dispatchEvent(new Event("error")));
  assert.equal(container.querySelector("video"), video);
});

test("artifact Markdown resolves playback beside the report and offers download on failure", async () => {
  const { container } = await render(createElement(ArtifactMarkdown, {
    projectId: "p", folder: "reports/eval", entries: [],
    markdown: "![Robot rollout](../rollout.mp4)\n\n![Remote](https://example.com/unsafe.mp4)",
  }));
  const videos = container.querySelectorAll("video");
  assert.equal(videos.length, 1);
  const source = videos[0].querySelector("source");
  const url = new URL(source.src);
  assert.equal(url.searchParams.get("path"), "reports/rollout.mp4");
  assert.equal(container.querySelector('a[href="https://example.com/unsafe.mp4"]').textContent, "Remote");
  await act(() => source.dispatchEvent(new Event("error")));
  assert.equal(container.querySelector("video"), null);
  const fallback = container.querySelector('[role="status"] a[download="rollout.mp4"]');
  assert.equal(fallback.href, source.src);
});

test("inline video warms metadata on hover and cycles playback speed", async () => {
  window.sessionStorage?.clear();
  const { container } = await render(createElement(ChatImageScope, { projectId: "p", sessionId: "s" },
    createElement(Md, { text: "![First](a.mp4)\n\nNext clip:\n\n![Second](b.mp4)" })));
  const videos = [...container.querySelectorAll("video")];
  assert.equal(videos.length, 2);
  assert.equal(videos[0].getAttribute("preload"), "none");

  // Hovering warms metadata without touching the sibling video.
  await act(() => videos[0].parentElement.dispatchEvent(new MouseEvent("mouseover", { bubbles: true })));
  assert.equal(videos[0].getAttribute("preload"), "metadata");
  assert.equal(videos[1].getAttribute("preload"), "none");

  // Opening the speed menu and selecting 1.25x / 1.5x updates playbackRate.
  const speedBtn = container.querySelector('button[aria-label="Playback speed 1x"]');
  assert.ok(speedBtn);
  await act(() => speedBtn.click());
  const option125 = [...container.querySelectorAll("button")].find((b) => b.textContent === "1.25×");
  assert.ok(option125);
  await act(() => option125.click());
  assert.equal(videos[0].playbackRate, 1.25);

  await act(() => videos[0].parentElement.dispatchEvent(new KeyboardEvent("keydown", { key: "]", bubbles: true })));
  assert.equal(videos[0].playbackRate, 1.5);
  await act(() => videos[0].parentElement.dispatchEvent(new KeyboardEvent("keydown", { key: "[", bubbles: true })));
  assert.equal(videos[0].playbackRate, 1.25);

  // Loop toggle sets the video loop attribute.
  const loopBtn = container.querySelector('button[aria-label="Loop"]');
  assert.ok(loopBtn);
  await act(() => loopBtn.click());
  assert.equal(videos[0].loop, true);

  // Shortcuts popover opens on click and allows customizing skip step.
  const shortcutsBtn = container.querySelector('button[aria-label="Shortcuts"]');
  assert.ok(shortcutsBtn);
  await act(() => shortcutsBtn.click());
  assert.ok(container.querySelector('[role="dialog"][aria-label="Shortcuts"]'));
  const arrowStepBtn = container.querySelector('button[aria-label="← / → Skip ±5s"]');
  assert.ok(arrowStepBtn);
  await act(() => arrowStepBtn.click());
  assert.ok(container.querySelector('button[aria-label="← / → Skip ±10s"]'));

  // Space on a focused button does not hijack activation to toggle playback.
  let playCalls = 0;
  videos[0].play = () => {
    playCalls += 1;
    return Promise.resolve();
  };
  await act(() => loopBtn.dispatchEvent(new KeyboardEvent("keydown", { key: " ", bubbles: true })));
  assert.equal(playCalls, 0);

  // Native ratechange syncs the pill and saved rate.
  videos[0].playbackRate = 2;
  await act(() => videos[0].dispatchEvent(new Event("ratechange")));
  assert.ok(container.querySelector('button[aria-label="Playback speed 2x"]'));
});

test("download fallback skips a failed primary source when a later source exists", async () => {
  const { container } = await render(createElement(ChatImageScope, { projectId: "p", sessionId: "s" },
    createElement(Md, { text: "![Clip](artifacts/clip.mp4)" })));
  const sources = [...container.querySelectorAll("source")];
  assert.ok(sources.length >= 2);
  // Simulate first candidate 404, then video element error (e.g. unsupported codec).
  await act(() => sources[0].dispatchEvent(new Event("error")));
  await act(() => container.querySelector("video").dispatchEvent(new Event("error")));
  const fallback = container.querySelector('[role="status"] a[download="clip.mp4"]');
  assert.equal(fallback.href, sources[1].src);
});
