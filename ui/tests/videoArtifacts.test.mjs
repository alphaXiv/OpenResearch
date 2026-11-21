import assert from "node:assert/strict";
import test from "node:test";
import { act, createElement } from "react";
import { ArtifactMarkdown } from "../src/components/ArtifactsTab.tsx";
import { FileTypeIcon, isVideoFile } from "../src/components/FileTypeIcon.tsx";
import { ChatImageScope, Md } from "../src/components/Md.tsx";
import { MediaPreview } from "../src/components/MediaPreview.tsx";
import { m } from "../src/paraglide/messages.js";
import { assistantMessage, renderChat, session, userMessage } from "./chat.mjs";
import { find, press, render, settle } from "./render.mjs";

async function openMenu(trigger) {
  await act(() => trigger.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, button: 2 })));
  await settle();
  return find('[role="menu"]');
}

test("video extensions and file icons distinguish video artifacts from plain documents", async () => {
  for (const name of ["rollout.mp4", "demo.webm", "clip.mov", "eval.mkv", "artifacts/rollout.mp4?v=1#t=2"]) {
    assert.equal(isVideoFile(name), true, name);
  }
  assert.equal(isVideoFile("plot.png"), false);
  assert.equal(isVideoFile("report.md"), false);

  const { container: videoIcon } = await render(createElement(FileTypeIcon, { name: "rollout.mp4" }));
  const { container: docIcon } = await render(createElement(FileTypeIcon, { name: "notes.txt" }));
  assert.ok(videoIcon.querySelector("svg")?.classList.contains("red"));
  assert.notEqual(videoIcon.innerHTML, docIcon.innerHTML);
});

test("chat and artifact markdown render local videos inline, link remote videos, and support captions and carousels", async () => {
  const markdown = [
    "![Remote rollout](https://example.com/demo.mp4)",
    '![Grasp rollout](artifacts/grasp.mp4 "Video 1. Grasp succeeds in **1.4 s**.")',
    "[**Video 1**](https://www.alphaxiv.org/abs/1234)",
    "![Baseline](artifacts/base.mp4)\n\n![Ours](artifacts/ours.webm \"Policy rollout\")",
  ].join("\n\n");

  const opened = [];
  const { container: chat } = await render(createElement(
    ChatImageScope,
    { projectId: "p", sessionId: "s" },
    createElement(Md, { text: markdown, onOpenFile: (path) => opened.push(path) }),
  ));

  assert.equal(chat.querySelector("a[href='https://example.com/demo.mp4']")?.textContent, "Remote rollout");
  const captioned = chat.querySelector("figure");
  assert.ok(captioned);
  const video = captioned.querySelector("video");
  assert.ok(video);
  assert.equal(video.getAttribute("aria-label"), "Grasp rollout");
  const url = new URL(video.getAttribute("src"), location.href);
  assert.equal(url.pathname, "/api/projects/p/files/file");
  assert.equal(url.searchParams.get("path"), "grasp.mp4");
  assert.equal(captioned.querySelector("figcaption")?.textContent, "Video 1. Grasp succeeds in 1.4 s.");

  const citation = [...chat.querySelectorAll("button")].find((button) => button.textContent === "Video 1");
  assert.ok(citation);
  await act(async () => citation.click());
  assert.deepEqual(opened, ["artifacts/grasp.mp4"]);

  const carousel = chat.querySelector('[role="region"]');
  assert.ok(carousel);
  assert.equal(carousel.querySelector("video")?.getAttribute("aria-label"), "Baseline");
  await act(async () => carousel.querySelector(`button[aria-label="${m.media_preview_next_image()}"]`).click());
  assert.equal(carousel.querySelector("video")?.getAttribute("aria-label"), "Ours");

  const entries = [{ path: "study/grasp.mp4", name: "grasp.mp4", isDir: false, size: 42, modifiedAt: 9, presentation: "video" }];
  const { container: report } = await render(createElement(ArtifactMarkdown, {
    projectId: "p",
    folder: "study",
    markdown: '![Grasp rollout](grasp.mp4 "Figure 1. Artifact video caption.")',
    entries,
  }));
  const reportVideo = report.querySelector("figure video");
  assert.ok(reportVideo);
  assert.match(reportVideo.getAttribute("src"), /path=study%2Fgrasp\.mp4&v=9:42$/);
  assert.equal(report.querySelectorAll("figcaption").length, 1);
  assert.equal(report.querySelector("figcaption")?.textContent, "Figure 1. Artifact video caption.");
});

test("chat inline video falls back across candidate roots and offers download on failure or disabled runtime", async (t) => {
  const { container } = await render(createElement(
    ChatImageScope,
    { projectId: "p", sessionId: "s" },
    createElement(Md, { text: "![Rollout](artifacts/rollout.mp4)" }),
  ));

  const video = container.querySelector("video");
  assert.match(video.getAttribute("src"), /\/api\/projects\/p\/files\/file\?path=rollout\.mp4$/);
  await act(() => video.dispatchEvent(new Event("error")));
  assert.match(video.getAttribute("src"), /\/api\/projects\/p\/file\/raw\?path=artifacts%2Frollout\.mp4&sessionId=s$/);
  await act(() => video.dispatchEvent(new Event("error")));
  assert.match(video.getAttribute("src"), /\/api\/projects\/p\/files\/file\?path=artifacts%2Frollout\.mp4$/);
  await act(() => video.dispatchEvent(new Event("error")));

  assert.equal(container.querySelector("video"), null);
  const fallback = container.querySelector("a[download='rollout.mp4']");
  assert.ok(fallback);

  window.__ORX_MEDIA_DISABLED__ = true;
  t.after(() => { delete window.__ORX_MEDIA_DISABLED__; });
  const { container: disabled } = await render(createElement(ArtifactMarkdown, {
    projectId: "p",
    folder: "",
    markdown: "![Rollout](rollout.mp4)",
    entries: [],
  }));
  assert.equal(disabled.querySelector("video"), null);
  assert.match(disabled.textContent, new RegExp(m.media_preview_install_runtime()));
  assert.ok(disabled.querySelector("a[download='rollout.mp4']"));
});

test("video context menu saves the video from chat, artifact markdown, and media preview", async (t) => {
  const downloads = [];
  t.mock.method(HTMLAnchorElement.prototype, "click", function () {
    if (this.hasAttribute("download")) downloads.push([this.getAttribute("href"), this.getAttribute("download")]);
  });

  const { container: chat } = await render(createElement(
    ChatImageScope,
    { projectId: "p" },
    createElement(Md, { text: "![Rollout](artifacts/rollout.mp4)" }),
  ));
  const menu = await openMenu(chat.querySelector("video"));
  assert.equal(menu.getAttribute("aria-label"), m.video_menu());
  await act(async () => find('[role="menuitem"]', m.video_save()).click());
  await settle();
  assert.equal(downloads.at(-1)[1], "rollout.mp4");

  const { container: preview } = await render(createElement(MediaPreview, { kind: "video", url: "/demo.webm", name: "demo.webm" }));
  const trigger = preview.querySelector("video");
  await act(() => trigger.focus());
  await press("F10", trigger, { shiftKey: true });
  assert.ok(find('[role="menuitem"]', m.video_save()));
  await press("Escape");
  await settle();
  assert.equal(find('[role="menu"]'), null);
});

test("assistant turn receipt and work disclosure surface rendered artifact videos", async () => {
  await renderChat("/projects/p/tasks/s", {
    sessions: [session("s")],
    transcripts: {
      s: [
        userMessage("u1", "Render the rollout"),
        assistantMessage("a1", [
          {
            id: "a1-tool",
            type: "tool",
            tool: "bash",
            state: { status: "completed", input: { command: "ffmpeg -i frames/%d.png artifacts/rollout.mp4" }, output: "wrote artifacts/rollout.mp4" },
          },
          { id: "a1-text", type: "text", text: "Rendered <file path=\"artifacts/rollout.mp4\" />." },
        ], "u1"),
      ],
    },
    routes: {
      "GET /api/projects/p/files": () => ({
        dir: "/tmp/artifacts",
        truncated: false,
        entries: [{ path: "rollout.mp4", name: "rollout.mp4", isDir: false, size: 1024, modifiedAt: 2_500, presentation: "video" }],
      }),
    },
  });

  const toggle = find("[data-work-toggle]");
  assert.match(toggle.textContent, new RegExp(m.chat_receipt_videos_one({ count: "1" })));
  await act(async () => toggle.click());
  await settle();

  const reveal = find(".video-reveal button");
  assert.match(reveal.textContent, new RegExp(m.activity_rendered_videos_one({ count: "1" })));
  await act(async () => reveal.click());
  await settle();
  assert.ok(document.querySelector('.video-reveal video[aria-label="rollout.mp4"]'));
});
