import assert from "node:assert/strict";
import { describe, test, type TestContext } from "node:test";
import { act, useState, type ReactNode } from "react";
import { ArtifactMarkdown } from "../src/components/ArtifactsTab.tsx";
import { HtmlPreview } from "../src/components/HtmlPreview.tsx";
import { ImageMenu } from "../src/components/ImageMenu.tsx";
import { ImageModal } from "../src/components/ImageModal.tsx";
import { ChatImageScope, Md } from "../src/components/Md.tsx";
import { MediaPreview } from "../src/components/MediaPreview.tsx";
import { MediaToolbarSlot } from "../src/components/mediaToolbar.tsx";
import { Toaster } from "../src/components/ui/Toast.tsx";
import { m } from "../src/paraglide/messages.js";
import { useLatexCompile } from "../src/useLatexCompile.ts";
import { useOverleafSync } from "../src/useOverleafSync.ts";
import { assistantMessage, renderChat, session, userMessage } from "./chat.ts";
import { find, press, render, serve, settle } from "./render.ts";

describe("restoring a LaTeX tab", () => {
  /** Mounts both file-viewer hooks over a backend that counts compiles, syncs and status polls. */
  async function viewer(t: TestContext, restored: boolean) {
    t.mock.timers.enable({ apis: ["setInterval"] });
    const calls = { compile: 0, sync: 0, status: 0, activated: 0 };
    const link = { projectId: "paper", url: "https://overleaf.com/project/paper" };
    const routes: Record<string, () => unknown> = {
      "GET /api/latex/engine": () => ({ engine: "tectonic", hint: null, installCommand: null }),
      "POST /api/projects/project/file/latex": () => { calls.compile++; return { ok: true, pdfPath: "paper.pdf", hadErrors: false, note: null }; },
      "GET /api/projects/project/file/overleaf": () => ({ hasToken: true, hasSession: false, link }),
      "POST /api/projects/project/file/overleaf": () => ({ hasToken: true, link }),
      "GET /api/projects/project/file/overleaf/status": () => { calls.status++; return { remoteChanged: true }; },
      "POST /api/projects/project/file/overleaf/sync": () => { calls.sync++; return { pulled: [], pushed: [], conflicts: [] }; },
      "POST /api/projects/project/file/overleaf/live": () => ({ key: "k", status: null }),
      "DELETE /api/projects/project/file/overleaf/live": () => ({ key: "k", status: null }),
      "POST /api/overleaf/token": () => ({ hasToken: true }),
    };
    serve((path, init) => routes[`${init.method ?? "GET"} ${path.split("?")[0]}`]?.());

    const hooks: { latex?: ReturnType<typeof useLatexCompile>; overleaf?: ReturnType<typeof useOverleafSync> } = {};
    function Viewer() {
      const [autoRun, setAutoRun] = useState(!restored);
      const common = { projectId: "project", filePath: "paper.tex", enabled: true, autoRun, onManualAction: () => { calls.activated++; setAutoRun(true); } };
      hooks.latex = useLatexCompile({ ...common, ready: true, source: "paper" });
      hooks.overleaf = useOverleafSync({ ...common, savedSource: "paper", dirty: false, onPulled: () => {} });
      return null;
    }
    await render(<Viewer />);
    await settle();
    return {
      calls,
      get latex() { return hooks.latex!; },
      get overleaf() { return hooks.overleaf!; },
      async act(action: () => unknown) {
        await act(async () => { await action(); });
        await settle();
      },
      async focus() {
        await act(() => { window.dispatchEvent(new Event("focus")); });
        await settle();
      },
      async poll() {
        await act(() => { t.mock.timers.tick(30_000); });
        await settle();
      },
    };
  }

  test("restored tabs load controls but focus and polling never compile or sync", async (t) => {
    const tab = await viewer(t, true);
    assert.equal(tab.latex.engine, "tectonic");
    assert.equal(tab.latex.compiled, null);
    assert.equal(tab.latex.showPdf, false);
    assert.equal(tab.overleaf.loaded, true);
    await tab.focus();
    await tab.poll();
    assert.deepEqual(tab.calls, { compile: 0, sync: 0, status: 0, activated: 0 });
  });

  test("explicit compile opts both hooks in without a duplicate initial compile", async (t) => {
    const tab = await viewer(t, true);
    await tab.act(() => tab.latex.compile());
    assert.deepEqual(tab.calls, { compile: 1, sync: 1, status: 0, activated: 1 });
    await tab.poll();
    assert.equal(tab.calls.status, 1);
    assert.equal(tab.calls.sync, 2);
  });

  test("explicit sync opts both hooks in without a duplicate initial sync", async (t) => {
    const tab = await viewer(t, true);
    await tab.act(() => tab.overleaf.sync());
    assert.deepEqual(tab.calls, { compile: 1, sync: 1, status: 0, activated: 1 });
    await tab.poll();
    assert.equal(tab.calls.sync, 2);
  });

  test("link-and-sync remains an explicit opt-in; saving a token alone is passive", async (t) => {
    const tab = await viewer(t, true);
    await tab.act(() => tab.overleaf.saveToken("token"));
    assert.equal(tab.calls.sync, 0);
    await tab.act(() => tab.overleaf.linkProject("paper"));
    assert.deepEqual(tab.calls, { compile: 1, sync: 1, status: 0, activated: 1 });
  });

  test("intentionally opened tabs retain automatic compile and sync", async (t) => {
    const tab = await viewer(t, false);
    assert.deepEqual(tab.calls, { compile: 1, sync: 1, status: 0, activated: 0 });
    await tab.focus();
    assert.equal(tab.calls.compile, 1);
    assert.equal(tab.calls.sync, 1);
    await tab.poll();
    assert.equal(tab.calls.sync, 2);
  });
});

describe("HTML preview assets", () => {
  test("external assets bypass the local resolver; relative ones keep the MIME gate", async () => {
    const types: Record<string, string> = { "/root/chart.png": "image/png", "/root/key.txt": "text/plain" };
    const fetched: string[] = [];
    serve((path) => {
      fetched.push(path);
      return new Response("data", { headers: { "content-type": types[path], "content-length": "4" } });
    });
    const resolved: string[] = [];
    const html = '<img src="https://cdn.example/a.png"><img src="//cdn.example/b.png"><script src="https://cdn.example/x.js"></script><img src="chart.png"><img src="key.txt">';
    const { container } = await render(
      <HtmlPreview html={html} truncated={false} url="/root/page.html" name="page.html" resolveSrc={(src) => { resolved.push(src); return `/root/${src}`; }} />,
    );
    await settle();

    assert.deepEqual(resolved, ["chart.png", "key.txt"]);
    assert.deepEqual(fetched, ["/root/chart.png", "/root/key.txt"]);
    const frame = new DOMParser().parseFromString(container.querySelector("iframe")?.getAttribute("srcdoc") ?? "", "text/html");
    assert.deepEqual([...frame.querySelectorAll("img, script[src]")].map((element) => element.getAttribute("src")), [
      "https://cdn.example/a.png", "https://cdn.example/b.png", "https://cdn.example/x.js", "data:image/png;base64,ZGF0YQ==", "key.txt",
    ]);
  });
});

describe("HTML preview links", () => {
  /** What the frame posts when a link in it is clicked; happy-dom runs no frame scripts. */
  const post = (frame: HTMLIFrameElement, href: string) => act(async () => {
    window.dispatchEvent(new MessageEvent("message", { data: { type: "orx-html-link", href }, source: frame.contentWindow }));
  });

  /** What a click inside `element` leaves the page with. */
  function clickInto(t: TestContext, element: Element, { active = true } = {}) {
    Object.defineProperty(navigator, "userActivation", { value: { isActive: active }, configurable: true });
    Object.defineProperty(document, "activeElement", { get: () => element, configurable: true });
    t.after(() => {
      Reflect.deleteProperty(navigator, "userActivation");
      Reflect.deleteProperty(document, "activeElement");
    });
  }

  function iframe(container: HTMLElement) {
    const frame = container.querySelector("iframe");
    assert.ok(frame);
    return frame;
  }

  async function preview(onOpenLink: (href: string) => void) {
    const { container } = await render(
      <HtmlPreview html="<p>dashboard</p>" truncated={false} url="/r/dash.html" name="dash.html" resolveSrc={() => null} onOpenLink={onOpenLink} />,
    );
    await settle();
    return iframe(container);
  }

  function captureWindowOpen(t: TestContext) {
    const opened: [string | URL | undefined, string | undefined, string | undefined][] = [];
    t.mock.method(window, "open", (url?: string | URL, target?: string, features?: string) => { opened.push([url, target, features]); return null; });
    return opened;
  }

  test("a relative link opens in the file pane and an external one in its own tab", async (t) => {
    const opened = captureWindowOpen(t);
    const files: string[] = [];
    const frame = await preview((href) => files.push(href));
    clickInto(t, frame);

    await post(frame, "../papers/p.pdf");
    await post(frame, "https://icml.cc/virtual/2026");
    await post(frame, "//neurips.cc/");
    await post(frame, "mailto:a@example.com");

    assert.deepEqual(files, ["../papers/p.pdf"]);
    assert.deepEqual(opened.map(([url]) => url), ["https://icml.cc/virtual/2026", "https://neurips.cc/", "mailto:a@example.com"]);
    assert.ok(opened.every(([, target, features]) => target === "_blank" && features?.includes("noopener")));
  });

  test("other schemes and other frames are ignored", async (t) => {
    const opened = captureWindowOpen(t);
    const files: string[] = [];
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
    const files: string[] = [];
    const frame = await preview((href) => files.push(href));
    const composer = document.body.appendChild(document.createElement("textarea"));
    t.after(() => composer.remove());

    clickInto(t, composer);
    await post(frame, "p.pdf");
    await post(frame, "https://example.com/");
    clickInto(t, frame, { active: false });
    await post(frame, "p.pdf");
    await post(frame, "https://example.com/");
    Reflect.deleteProperty(navigator, "userActivation");
    await post(frame, "p.pdf");

    assert.deepEqual(files, []);
    assert.deepEqual(opened, []);
  });

  const chat = (src: string, onOpenFile?: (path: string) => void) => (
    <ChatImageScope projectId="p"><Md text={`![dashboard](${src})`} onOpenFile={onOpenFile} /></ChatImageScope>
  );

  async function chatFigure(t: TestContext, src: string, onOpenFile?: (path: string) => void) {
    serve((path) => path.includes(".html") ? new Response("<p>dashboard</p>", { headers: { "content-type": "text/html" } }) : undefined);
    const view = await render(chat(src, onOpenFile));
    await settle();
    const frame = iframe(view.container);
    clickInto(t, frame);
    return { ...view, frame };
  }

  for (const [src, opened] of [
    ["artifacts/reports/dash.html", ["artifacts/papers/p.pdf", "artifacts/notes.md"]],
    ["reports/dash.html", ["papers/p.pdf", "notes.md"]],
    ["/abs/reports/dash.html", ["/abs/papers/p.pdf", "/notes.md"]],
    ["C:/reports/dash.html", ["C:/papers/p.pdf", "C:/notes.md"]],
  ] satisfies [string, string[]][]) {
    test(`a link in a chat figure at ${src} resolves where the file pane would`, async (t) => {
      const files: string[] = [];
      const { frame } = await chatFigure(t, src, (path) => files.push(path));

      await post(frame, "../papers/p.pdf");
      await post(frame, "/notes.md");
      assert.deepEqual(files, opened);
    });
  }

  test("a chat figure keeps its frame when the chat passes a fresh callback", async (t) => {
    const files: string[] = [];
    const { frame, rerender } = await chatFigure(t, "artifacts/reports/dash.html", (path) => files.push(`old:${path}`));

    await rerender(chat("artifacts/reports/dash.html", (path) => files.push(`new:${path}`)));
    await settle();
    assert.equal(document.querySelector("iframe"), frame);
    await post(frame, "p.pdf");
    assert.deepEqual(files, ["new:artifacts/reports/p.pdf"]);
  });

  test("a chat figure's links open once the chat can open files", async (t) => {
    const files: string[] = [];
    const { frame, rerender } = await chatFigure(t, "artifacts/reports/dash.html");

    await rerender(chat("artifacts/reports/dash.html", (path) => files.push(path)));
    await settle();
    assert.equal(document.querySelector("iframe"), frame);
    await post(frame, "p.pdf");
    assert.deepEqual(files, ["artifacts/reports/p.pdf"]);
  });
});

describe("the image menu", () => {
  const png = new Blob([new Uint8Array([137, 80, 78, 71])], { type: "image/png" });
  const withToasts = (element: ReactNode) => render(<><Toaster />{element}</>);
  const bareImage = () => <ImageMenu src="/a.png" name="a.png"><img src="/a.png" alt="" /></ImageMenu>;
  const pageText = () => document.body.textContent ?? "";

  // happy-dom draws nothing, so the canvas stands in for the browser's encoder.
  function fakeCanvas(t: TestContext, context: { drawImage(): void } | null = { drawImage() {} }) {
    t.mock.method(HTMLCanvasElement.prototype, "getContext", () => context);
    t.mock.method(HTMLCanvasElement.prototype, "toBlob", (done: BlobCallback) => done(png));
    t.mock.getter(HTMLImageElement.prototype, "naturalWidth", () => 640);
    t.mock.getter(HTMLImageElement.prototype, "naturalHeight", () => 480);
  }

  /** Each clipboard write as its items' types and blobs; `write` settles the write. */
  function recordWrites(t: TestContext, write = async () => {}) {
    const writes: Record<string, Blob>[] = [];
    t.mock.method(navigator.clipboard, "write", async (items: ClipboardItem[]) => {
      for (const item of items) writes.push(Object.fromEntries(await Promise.all(item.types.map(async (type) => [type, await item.getType(type)] as const))));
      return write();
    });
    return writes;
  }

  /** Records each download link a click follows, as its href and file name. */
  function recordDownloads(t: TestContext) {
    const downloads: [string | null, string | null][] = [];
    t.mock.method(HTMLAnchorElement.prototype, "click", function (this: HTMLAnchorElement) {
      if (this.hasAttribute("download")) downloads.push([this.getAttribute("href"), this.getAttribute("download")]);
    });
    return downloads;
  }

  async function openMenu(trigger: Element) {
    await act(async () => { trigger.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, button: 2 })); });
    await settle();
    return find('[role="menu"]');
  }

  async function choose(label: string) {
    await act(async () => { find('[role="menuitem"]', label)!.click(); });
    await settle();
  }

  const copyFrom = async (container: HTMLElement) => {
    await openMenu(container.querySelector("img")!);
    await choose(m.image_copy());
  };

  test("copying an agent's figure puts only the image on the clipboard", async (t) => {
    fakeCanvas(t);
    const writes = recordWrites(t);
    const { container } = await withToasts(<ChatImageScope projectId="p"><Md text="![Loss curve](figures/loss.png)" /></ChatImageScope>);

    const menu = await openMenu(container.querySelector('img[alt="Loss curve"]')!);
    assert.equal(menu?.getAttribute("aria-label"), m.image_menu());
    await choose(m.image_copy());

    assert.deepEqual(writes.map((item) => Object.keys(item)), [["image/png"]]);
    assert.equal(writes[0]["image/png"].type, "image/png");
    assert.ok(pageText().includes(m.common_copied()));
  });

  test("a failed copy says so", async (t) => {
    fakeCanvas(t);
    recordWrites(t, async () => { throw new Error("Write permission denied."); });
    const { container } = await withToasts(bareImage());
    await copyFrom(container);

    assert.ok(pageText().includes(m.image_copy_failed()));
    assert.match(pageText(), /Write permission denied/);
  });

  test("copy starts the clipboard write inside the click, before the image is encoded", async (t) => {
    fakeCanvas(t);
    let decoded = () => {};
    t.mock.method(HTMLImageElement.prototype, "decode", () => new Promise<void>((resolve) => { decoded = resolve; }));
    const items: ClipboardItem[] = [];
    t.mock.method(navigator.clipboard, "write", (written: ClipboardItem[]) => { items.push(...written); return Promise.resolve(); });
    const { container } = await withToasts(bareImage());
    await copyFrom(container);

    assert.deepEqual(items.map((item) => item.types), [["image/png"]]);
    const blob = items[0].getType("image/png");
    await act(async () => { decoded(); });
    assert.equal((await blob).type, "image/png");
  });

  test("an image that didn't load says so instead of copying nothing", async (t) => {
    fakeCanvas(t);
    t.mock.method(HTMLImageElement.prototype, "decode", async () => { throw new DOMException("broken", "EncodingError"); });
    const writes = recordWrites(t);
    const { container } = await withToasts(bareImage());
    await copyFrom(container);

    assert.deepEqual(writes, []);
    assert.ok(pageText().includes(m.image_copy_not_loaded()));
  });

  test("an image too large to draw points to Save image", async (t) => {
    fakeCanvas(t, null);
    recordWrites(t);
    const { container } = await withToasts(bareImage());
    await copyFrom(container);

    assert.ok(pageText().includes(m.image_copy_too_large()));
  });

  test("save downloads the image under its name, from a link wrapping it", async (t) => {
    const downloads = recordDownloads(t);
    const src = "/api/chat/attachments/plot.png";
    const { container } = await render(<ImageMenu src={src} name="plot.png"><a href={src}><img src={src} alt="" /></a></ImageMenu>);

    await openMenu(container.querySelector("a")!);
    await choose(m.image_save());

    assert.deepEqual(downloads, [[src, "plot.png"]]);
  });

  test("an artifact's image saves under its own file name", async (t) => {
    const downloads = recordDownloads(t);
    const { container } = await render(<ArtifactMarkdown projectId="p" folder="" markdown="![Plot](figures/loss.png)" entries={[]} />);

    await openMenu(container.querySelector("img")!);
    await choose(m.image_save());

    assert.deepEqual(downloads.map(([, name]) => name), ["loss.png"]);
  });

  test("an image file's preview copies it from the toolbar", async (t) => {
    fakeCanvas(t);
    const writes = recordWrites(t);
    const slot = document.body.appendChild(document.createElement("div"));
    t.after(() => slot.remove());
    await render(<MediaToolbarSlot value={slot}><MediaPreview kind="image" url="/plot.png" name="plot.png" /></MediaToolbarSlot>);

    await act(async () => { slot.querySelector<HTMLElement>(`button[aria-label="${m.image_copy()}"]`)!.click(); });
    await settle();

    assert.deepEqual(writes.map((item) => Object.keys(item)), [["image/png"]]);
  });

  test("the image menu opens from the keyboard and returns focus on Escape", async () => {
    const { container } = await render(<ImageMenu src="/a.png" name="a.png"><button type="button"><img src="/a.png" alt="Plot" /></button></ImageMenu>);
    const trigger = container.querySelector("button")!;
    await act(async () => { trigger.focus(); });

    await press("F10", trigger, { shiftKey: true });
    assert.ok(find('[role="menuitem"]', m.image_copy()));
    await press("Escape");
    await settle();
    assert.equal(find('[role="menu"]'), null);
    assert.equal(document.activeElement, trigger);
  });

  test("the image viewer copies the image it shows", async (t) => {
    fakeCanvas(t);
    const writes = recordWrites(t);
    await render(<ImageModal src="/a.png" alt="Plot" name="a.png" onClose={() => {}} />);
    await act(async () => { find('[role="dialog"] img')!.dispatchEvent(new Event("load")); });

    await act(async () => { find(`button[aria-label="${m.image_copy()}"]`)!.click(); });
    await settle();

    assert.deepEqual(writes.map((item) => Object.keys(item)), [["image/png"]]);
  });

  test("moving through a figure's menu leaves the chat where it was", async () => {
    await renderChat("/projects/p/tasks/s", {
      sessions: [session("s")],
      transcripts: { s: [userMessage("u1", "Plot it"), assistantMessage("a1", "![Loss curve](figures/loss.png)", "u1")] },
    });
    const row = find('[role="article"] img[alt="Loss curve"]')!.closest<HTMLElement>('[role="article"]')!;
    // A focused row scrolls itself into view, so the row must never take focus here.
    const rowFocus: (Element | null)[] = [];
    row.addEventListener("focus", () => { rowFocus.push(document.activeElement); });

    await openMenu(row.querySelector("img")!);
    const copy = find('[role="menuitem"]', m.image_copy())!;
    await act(async () => { copy.focus(); });
    await settle();

    assert.deepEqual(rowFocus, []);
    assert.equal(document.activeElement, copy);
  });
});
