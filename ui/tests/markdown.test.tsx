import assert from "node:assert/strict";
import { describe, test } from "node:test";
import { markdown as markdownLanguage } from "@codemirror/lang-markdown";
import { ensureSyntaxTree } from "@codemirror/language";
import { EditorSelection, EditorState } from "@codemirror/state";
import { act, type ReactElement } from "react";
import remarkParse from "remark-parse";
import remarkRehype from "remark-rehype";
import { unified } from "unified";
import type { ArtifactEntry, ChatSession, Experiment, Project, Run } from "../src/api.ts";
import {
  escapeMarkdownText,
  fencedCodeMarkdown,
  formatMath,
  headingMarkdown,
  inlineCodeMarkdown,
  isLegacyFingerprintMatch,
  listItemMarkdown,
  orderedListMarkdown,
  shouldRecoverLegacyMath,
  tableMarkdown,
} from "../src/components/annotationMarkdown.ts";
import { ArtifactMarkdown } from "../src/components/ArtifactsTab.tsx";
import { ExperimentOverview } from "../src/components/ExperimentOverview.tsx";
import { ChatImageScope, Md } from "../src/components/Md.tsx";
import { healKatexSource } from "../src/katexHealing.ts";
import { findMathTokens, selectionOverMarks } from "../src/markdownLivePreview.ts";
import { normalizeMarkdownForRendering } from "../src/markdownNormalization.ts";
import {
  chatImageTarget,
  chatImageTargets,
  citedFilePath,
  documentAssetTarget,
  encodeMarkdownPath,
  firstCitedLine,
  isExternalMarkdownTarget,
  markdownTargetUrl,
  nativeMarkdownPath,
  rehypeSafeUrls,
  resolveMarkdownTarget,
  splitLineSuffix,
} from "../src/markdownTarget.ts";
import { remarkFigures } from "../src/remarkFigures.ts";
import { render, serveApp, settle } from "./render.ts";

/** The parts of an HTML syntax tree these tests read. */
interface HtmlNode {
  type: string;
  tagName?: string;
  value?: string;
  properties?: Record<string, unknown>;
  children?: HtmlNode[];
}

/** The HTML tree `text` turns into, without the React renderer. */
function htmlTree(text: string, plugins: "links" | "safe" | "figures"): HtmlNode {
  if (plugins === "figures") {
    const processor = unified().use(remarkParse).use(remarkFigures).use(remarkRehype);
    return processor.runSync(processor.parse(text));
  }
  if (plugins === "safe") {
    const processor = unified().use(remarkParse).use(remarkRehype).use(rehypeSafeUrls);
    return processor.runSync(processor.parse(text));
  }
  const processor = unified().use(remarkParse).use(remarkRehype);
  return processor.runSync(processor.parse(text));
}

/** The child at each index in turn, failing where the tree has none. */
function child(node: HtmlNode, ...path: number[]): HtmlNode {
  let current = node;
  for (const index of path) {
    const next = current.children?.[index];
    assert.ok(next, `no child ${index} under ${current.tagName ?? current.type}`);
    current = next;
  }
  return current;
}

/** The properties of the first element `[x](target)` renders. */
const linkProperties = (target: string, plugins: "links" | "safe") => child(htmlTree(`[x](${target})`, plugins), 0, 0).properties ?? {};

describe("markdown targets", () => {
  test("repository markdown resolves images relative to the document", () => {
    assert.deepEqual(resolveMarkdownTarget("", "dev/logo.png"), {
      path: "dev/logo.png",
      query: "",
      hash: "",
    });
    assert.deepEqual(resolveMarkdownTarget("docs/guides", "../../images/chart 1.png?raw=1#plot"), {
      path: "images/chart 1.png",
      query: "raw=1",
      hash: "#plot",
    });
    assert.deepEqual(resolveMarkdownTarget("docs", "/assets/logo.svg"), {
      path: "assets/logo.svg",
      query: "",
      hash: "",
    });
  });

  test("markdown paths decode percent-encoded reserved filename characters once", () => {
    assert.deepEqual(resolveMarkdownTarget("docs", "figures/chart%231.png"), {
      path: "docs/figures/chart#1.png",
      query: "",
      hash: "",
    });
    assert.equal(resolveMarkdownTarget("", "a%3Fb%26c%3Ad.png")?.path, "a?b&c:d.png");
    assert.deepEqual(resolveMarkdownTarget("docs", "chart%231.png?raw=1#plot"), {
      path: "docs/chart#1.png",
      query: "raw=1",
      hash: "#plot",
    });
    assert.equal(resolveMarkdownTarget("docs", "chart%25231.png")?.path, "docs/chart%231.png");
    assert.deepEqual(chatImageTarget("figures/chart%231.png"), {
      path: "figures/chart#1.png",
      hash: "",
      source: "checkout",
    });
  });

  test("markdown link paths keep a percent that Markdown left literal", () => {
    const linked = (target: string) => resolveMarkdownTarget("notes", String(linkProperties(target, "links").href))?.path ?? null;
    assert.equal(linked("数据.md"), "notes/数据.md");
    assert.equal(linked("50%off.md"), "notes/50%off.md");
    assert.equal(linked("50%off-数据.md"), "notes/50%off-数据.md");
    assert.equal(linked("a%20b.md"), "notes/a b.md");
    assert.equal(linked("50%.md"), "notes/50%.md");
    // Two hex digits after `%` read as an escape, so these never name a literal `%ab` or `%E6` file.
    assert.equal(linked("50%E6%95%B0.md"), "notes/50数.md");
    assert.equal(linked("50%ab.md"), null);
  });

  test("artifact links encode non-ASCII and literal-percent filenames once, keep versions, and reject root escapes", async () => {
    const artifactHref = async (markdown: string, folder = "notes", entries: ArtifactEntry[] = []) => {
      const { container } = await render(<ArtifactMarkdown projectId="p" folder={folder} markdown={markdown} entries={entries} />);
      return container.querySelector(".md a, .md span")?.getAttribute("href") ?? null;
    };
    const file = (path: string) => `/api/projects/p/files/file?path=${encodeURIComponent(path)}`;
    assert.equal(await artifactHref("[data](数据.md#top)"), `${file("notes/数据.md")}#top`);
    assert.equal(await artifactHref("[sale](50%off.md?raw=1)"), `${file("notes/50%off.md")}&raw=1`);
    assert.equal(await artifactHref("[mixed](50%off-数据.md)"), file("notes/50%off-数据.md"));
    assert.equal(await artifactHref("[space](a%20b.md)"), file("notes/a b.md"));
    assert.equal(await artifactHref("[bare](50%.md)"), file("notes/50%.md"));
    const entries: ArtifactEntry[] = [{ path: "notes/数据.md", name: "数据.md", isDir: false, size: 3, modifiedAt: 7 }];
    assert.equal(await artifactHref("[data](数据.md?path=x#top)", "notes", entries), `${file("notes/数据.md")}&v=7:3#top`);
    assert.equal(await artifactHref("[out](../../50%off.md)"), null);
  });

  test("re-resolved markdown paths are decoded only once", () => {
    for (const name of ["chart#1.png", "chart%231.png", "a?b&c:d.png", "100%.png", "my figs/a b.png"]) {
      assert.equal(resolveMarkdownTarget("", encodeMarkdownPath(name))?.path, name);
    }
    const docLink = (target: string) => resolveMarkdownTarget("docs", target)?.path ?? null;
    assert.equal(citedFilePath("foo%2523bar.py", docLink), "docs/foo%23bar.py");
    assert.equal(citedFilePath("foo%23bar.py", docLink), "docs/foo#bar.py");
    assert.equal(citedFilePath("foo%2523bar.py"), "foo%23bar.py");
    assert.equal(citedFilePath("%E0%A4%A"), null);
    const figure = chatImageTarget("figures/chart%231.png");
    assert.ok(figure);
    assert.equal(docLink(encodeMarkdownPath(figure.path)), "docs/figures/chart#1.png");
  });

  test("chat file links decode reserved filename characters without a resolver", () => {
    for (const [target, filename] of [
      ["chart%231.png", "chart#1.png"],
      ["chart%3F1.png", "chart?1.png"],
      ["chart%26draft.png", "chart&draft.png"],
      ["chart%3A42.py", "chart:42.py"],
      ["chart%25231.png", "chart%231.png"],
    ]) {
      assert.equal(citedFilePath(target), filename);
    }
    assert.equal(citedFilePath("bad%escape.png"), null);
    assert.equal(citedFilePath("%00.png"), null);
  });

  test("document assets resolve relative to the decoded document path once", () => {
    const asset = (path: string, src: string) => documentAssetTarget(path, src, true);
    assert.deepEqual(asset("my figs/plot.html", "chart%231.png#x"), { path: "my figs/chart#1.png", query: "", hash: "#x" });
    assert.equal(asset("figs/plot.html", "chart%25231.png")?.path, "figs/chart%231.png");
    assert.equal(asset("figs/a%25b/plot.html", "c.png")?.path, "figs/a%25b/c.png");
    assert.equal(asset("figs/plot.html", "a%3Fb.png")?.path, "figs/a?b.png");
    assert.equal(asset("plot.html", "a%3Ab.png")?.path, "a:b.png");
    assert.equal(asset("/tmp/r/plot.html", "../a%231.png")?.path, "/tmp/a#1.png");
    assert.equal(asset("C:/figs/plot.html", "chart.png")?.path, "C:/figs/chart.png");
    for (const src of ["%E0%A4%A", "a%00.png", "../../x.png"]) assert.equal(asset("figs/plot.html", src), null, src);
  });

  test("markdown -> nested HTML -> parent-relative image resolves against the Markdown folder first", () => {
    const html = resolveMarkdownTarget("/tmp/reports", "run/chart.html", true);
    assert.equal(html?.path, "/tmp/reports/run/chart.html");
    assert.equal(documentAssetTarget(html!.path, "../../shared.png", true)?.path, "/tmp/shared.png");
    const stored = resolveMarkdownTarget("reports", "run/chart.html");
    assert.ok(stored);
    assert.equal(documentAssetTarget(stored.path, "../../shared.png")?.path, "shared.png");
    assert.equal(documentAssetTarget(stored.path, "../../../shared.png"), null);
  });

  test("markdown paths cannot escape their root", () => {
    assert.equal(resolveMarkdownTarget("docs", "../../secret.png"), null);
    assert.equal(resolveMarkdownTarget("", "../secret.png"), null);
    assert.equal(resolveMarkdownTarget("", "%E0%A4%A"), null);
    assert.equal(resolveMarkdownTarget("", "..%2Fsecret.png"), null);
    assert.equal(resolveMarkdownTarget("", "a%00.png"), null);
  });

  test("absolute markdown files preserve filesystem-rooted image paths", () => {
    assert.deepEqual(resolveMarkdownTarget("/tmp/reports", "../images/chart.png", true), {
      path: "/tmp/images/chart.png",
      query: "",
      hash: "",
    });
  });

  test("absolute Windows markdown files keep their drive", () => {
    assert.equal(resolveMarkdownTarget("C:/docs/reports", "/images/chart.png", true)?.path, "C:/images/chart.png");
    assert.equal(resolveMarkdownTarget("C:/docs/reports", "../images/chart.png", true)?.path, "C:/docs/images/chart.png");
    assert.equal(resolveMarkdownTarget("C:", "chart.png", true)?.path, "C:/chart.png");
    assert.equal(resolveMarkdownTarget("C:/docs", "../../chart.png", true), null);
  });

  test("external image targets remain external", () => {
    assert.equal(isExternalMarkdownTarget("https://example.com/image.png"), true);
    assert.equal(isExternalMarkdownTarget("data:image/png;base64,AAAA"), true);
    assert.equal(isExternalMarkdownTarget("../images/chart.png"), false);
  });

  test("resolved image URLs preserve query parameters and fragments", () => {
    const target = resolveMarkdownTarget("docs", "image.png?raw=1#preview");
    assert.ok(target);
    assert.equal(
      markdownTargetUrl("/api/file/raw?path=docs%2Fimage.png", target),
      "/api/file/raw?path=docs%2Fimage.png&raw=1#preview",
    );
  });

  test("chat images resolve local paths without crossing the session root", () => {
    assert.deepEqual(chatImageTarget("paper/figures/plot%20one.png"), {
      path: "paper/figures/plot one.png", hash: "", source: "checkout",
    });
    assert.equal(chatImageTarget("/tmp/figure.png")?.source, "absolute");
    assert.equal(chatImageTarget("~/figures/figure.png")?.source, "absolute");
    assert.deepEqual(chatImageTarget("C:/papers/figure.png"), {
      path: "C:/papers/figure.png", hash: "", source: "absolute",
    });
    for (const src of ["C%3A/papers/figure.png", "C%3A%5Cpapers%5Cfigure.png"]) {
      assert.deepEqual(chatImageTarget(src), {
        path: "C:/papers/figure.png", hash: "", source: "absolute",
      }, src);
    }
    assert.deepEqual(chatImageTarget("artifacts/paper/figure.png"), {
      path: "paper/figure.png", hash: "", source: "artifact",
    });
    for (const src of ["../secret.png", "%E0%A4%A", "javascript:alert(1)", "data:text/html,test", "https://example.com/image.png"]) {
      assert.equal(chatImageTarget(src), null, src);
    }
  });

  test("chat image URLs discard injected query parameters and preserve SVG fragments", () => {
    assert.deepEqual(chatImageTarget("figure.svg?path=/secret&sessionId=other#diagram"), {
      path: "figure.svg", hash: "#diagram", source: "checkout",
    });
    assert.equal(chatImageTarget("figures/100%25.png")?.path, "figures/100%.png");
    assert.equal(chatImageTarget(String.raw`C:\papers\figure.png`)?.path, "C:/papers/figure.png");
  });

  test("chat artifact images retain existing lookup order before trying a nested artifacts folder", () => {
    for (const ext of ["html", "svg", "png"]) {
      const path = `tiny-learning-rate-comparison/chart.${ext}`;
      assert.deepEqual(chatImageTargets(`artifacts/${path}`), [
        { path, hash: "", source: "artifact" },
        { path: `artifacts/${path}`, hash: "", source: "checkout" },
        { path: `artifacts/${path}`, hash: "", source: "artifact" },
      ]);
    }
    assert.deepEqual(chatImageTargets("artifacts/chart%25231.svg?path=/secret#plot"), [
      { path: "chart%231.svg", hash: "#plot", source: "artifact" },
      { path: "artifacts/chart%231.svg", hash: "#plot", source: "checkout" },
      { path: "artifacts/chart%231.svg", hash: "#plot", source: "artifact" },
    ]);
  });

  test("HTML assets resolve in the root of the candidate that served the document", () => {
    const [artifact, checkout, nested] = chatImageTargets("artifacts/run/chart.html");
    const asset = (figure: { path: string }, src: string) => documentAssetTarget(figure.path, src, true)?.path ?? null;
    assert.deepEqual([artifact, checkout, nested].map((figure) => asset(figure, "chart%231.png")),
      ["run/chart#1.png", "artifacts/run/chart#1.png", "artifacts/run/chart#1.png"]);
    assert.equal(asset(artifact, "../shared.png"), "shared.png");
    assert.equal(asset(artifact, "../../shared.png"), null);
    assert.equal(asset(checkout, "../../shared.png"), "shared.png");
    assert.equal(asset(nested, "../../shared.png"), "shared.png");
    assert.deepEqual(documentAssetTarget(nested.path, "chart%25231.svg?path=/secret#plot", true),
      { path: "artifacts/run/chart%231.svg", query: "path=/secret", hash: "#plot" });
    for (const src of ["../../../secret.png", "..%2F..%2F..%2Fsecret.png", "%E0%A4%A", "a%00.png"]) {
      assert.equal(asset(nested, src), null, src);
    }
  });

  test("non-artifact images do not gain fallbacks and invalid paths stay rejected", () => {
    for (const src of ["paper/figure.png", "/tmp/figure.png", "~/figure.png", "C:/papers/figure.png"]) {
      assert.deepEqual(chatImageTargets(src), [chatImageTarget(src)]);
    }
    for (const src of ["../secret.png", "artifacts/../../secret.png", "%E0%A4%A", "javascript:1", "https://example.com/image.png"]) {
      assert.deepEqual(chatImageTargets(src), [], src);
    }
  });

  test("file citations split off their line suffix", () => {
    assert.deepEqual(splitLineSuffix("src/foo.py:42"), { path: "src/foo.py", line: 42 });
    assert.deepEqual(splitLineSuffix("foo.py:42:7"), { path: "foo.py", line: 42 });
    assert.deepEqual(splitLineSuffix("Makefile:42"), { path: "Makefile", line: 42 });
    assert.deepEqual(splitLineSuffix("foo.py:42-50"), { path: "foo.py", line: 42 });
    assert.deepEqual(splitLineSuffix("src/foo.py#L42"), { path: "src/foo.py", line: 42 });
    assert.deepEqual(splitLineSuffix("src/foo.py#L42C3-L50C1"), { path: "src/foo.py", line: 42 });
    assert.deepEqual(splitLineSuffix("src/foo.py"), { path: "src/foo.py" });
    assert.deepEqual(splitLineSuffix("docs/guide.md#setup"), { path: "docs/guide.md#setup" });
    assert.deepEqual(splitLineSuffix("C:/repo/foo.py"), { path: "C:/repo/foo.py" });
    assert.deepEqual(splitLineSuffix("C:/repo/foo.py:42"), { path: "C:/repo/foo.py", line: 42 });
    assert.deepEqual(splitLineSuffix("foo.py:0"), { path: "foo.py" });
    assert.deepEqual(splitLineSuffix("#L42"), { path: "#L42" });
  });

  test("cited line ranges resolve to their first line", () => {
    assert.equal(firstCitedLine("20"), 20);
    assert.equal(firstCitedLine("20-40"), 20);
    assert.equal(firstCitedLine("L20-L40"), 20);
    assert.equal(firstCitedLine("x"), undefined);
    assert.equal(firstCitedLine("-5"), undefined);
  });

  test("cited hrefs are sanitized and carried out of band", () => {
    const link = (target: string) => linkProperties(target, "safe");
    assert.deepEqual(link("Makefile:42"), { href: "", "data-cited-href": "Makefile:42" });
    assert.deepEqual(link("src/foo.py:42"), { href: "src/foo.py:42", "data-cited-href": "src/foo.py:42" });
    assert.deepEqual(link("javascript:1"), { href: "", "data-cited-href": "javascript:1" });
    assert.equal(link("javascript:alert(1)//x.py:1").href, "");
    assert.deepEqual(link("https://example.com/docs"), { href: "https://example.com/docs" });
  });

  test("native links reach the file handler without document-relative rebasing", () => {
    const contextual = (path: string) => resolveMarkdownTarget("docs", path)?.path ?? null;
    for (const [input, expected] of [
      ["C:/reports/report.pdf", "C:/reports/report.pdf"],
      [String.raw`C:\reports\notes.txt`, "C:/reports/notes.txt"],
      ["C%3A%5Creports%5Cnotes.txt", "C:/reports/notes.txt"],
      ["file:///C:/reports/report%20one.pdf", "C:/reports/report one.pdf"],
      ["file://localhost/tmp/report.csv", "/tmp/report.csv"],
      ["file:///tmp/a%2523%23.txt", "/tmp/a%23#.txt"],
      ["file:///tmp/report.pdf?download=1#page=2", "/tmp/report.pdf"],
    ]) {
      assert.equal(nativeMarkdownPath(input), expected, input);
      assert.equal(citedFilePath(input, contextual), expected, input);
    }
    assert.equal(citedFilePath("notes.txt", contextual), "docs/notes.txt");
    for (const input of ["file://server/share/a.txt", "file:relative.txt", "file:///tmp/%00.txt", "file:///tmp/%ZZ", "file:////server/share/a.txt", "C:/bad%ZZ", "https://example.com/a.pdf", "//example.com/a.pdf"]) {
      assert.equal(nativeMarkdownPath(input), null, input);
    }
  });

  test("local-link metadata survives while browser href stays sanitized", () => {
    for (const target of ["C:/report.pdf", "file:///tmp/notes.txt", "C%3A/report.pdf", "file:///C:/main.rs#L42"]) {
      const properties = linkProperties(target, "safe");
      assert.equal(properties["data-cited-href"], target);
      if (!target.startsWith("C%3A")) assert.equal(properties.href, "");
    }
  });
});

describe("markdown images", () => {
  const markdown = [
    "![Remote](https://example.com/a.png)",
    "![Protocol relative](//example.com/b.png)",
    "![](HTTPS://example.com/no-alt.png)",
    "[![Badge](https://example.com/badge.svg)](https://example.com/ci)",
    "![Local](plot.png)",
  ].join("\n\n");

  const surfaces: [string, ReactElement][] = [
    ["chat", <ChatImageScope projectId="p"><Md text={markdown} /></ChatImageScope>],
    ["artifact", <ArtifactMarkdown projectId="p" folder="" markdown={markdown} entries={[]} />],
  ];

  for (const [name, element] of surfaces) {
    test(`${name} markdown links remote images instead of loading them`, async () => {
      const { container } = await render(element);

      const images = [...container.querySelectorAll("img")];
      assert.deepEqual(images.map((image) => image.getAttribute("alt")), ["Local"]);
      assert.ok(!images[0].getAttribute("src")?.includes("example.com"));

      const links = [...container.querySelectorAll("a[href*='example.com']")];
      assert.deepEqual(links.map((link) => [link.getAttribute("href"), link.textContent]).slice(0, 3), [
        ["https://example.com/a.png", "Remote"],
        ["//example.com/b.png", "Protocol relative"],
        ["HTTPS://example.com/no-alt.png", "HTTPS://example.com/no-alt.png"],
      ]);
      assert.equal(container.querySelector("a a"), null);
    });
  }

  const experiment: Experiment = {
    id: "e", projectId: "p", slug: "exp", branchName: "exp", description: "![plot](artifacts/example.svg)",
    runCommand: "python train.py", agentStatus: "idle", createdAt: 0, updatedAt: 0, chatSessionId: "s", archived: false,
  };
  const run: Run = {
    id: "r", experimentId: "e", projectId: "p", status: "done", resultMarkdown: "![loss](figures/loss.png)",
    createdAt: 0, updatedAt: 0, endedAt: 0, contact: null, cancelling: false, lostReason: null, host: null,
  };

  /** The overview's images by alt text, over a backend listing these chats, or failing to list any when undefined. */
  async function experimentImages(sessions: Partial<ChatSession>[] | undefined) {
    serveApp({ "GET /api/chat/sessions": () => sessions && { sessions } });
    const noop = () => {};
    const { container } = await render(
      <ExperimentOverview
        experiment={experiment}
        lineageNode={null}
        parentExperiment={null}
        project={{ id: "p", githubEnabled: false } as Project}
        runs={[run]}
        onOpenExperiment={noop}
        onOpenFile={noop}
        onOpenRun={noop}
        onOpenLogs={noop}
        onOpenTrackio={noop}
        onOpenCode={noop}
        onOpenDiff={noop}
      />,
    );
    await settle();
    return Object.fromEntries([...container.querySelectorAll("img")].map((image) => [image.alt, new URL(image.src, location.href)]));
  }

  test("experiment descriptions and run results load project images from the experiment's chat", async () => {
    const sources = await experimentImages([{ id: "s", projectId: "p", harness: "claude-code" }]);
    assert.equal(sources.plot.pathname, "/api/projects/p/files/file");
    assert.equal(sources.plot.searchParams.get("path"), "example.svg");
    assert.equal(sources.loss.pathname, "/api/projects/p/file/raw");
    assert.equal(sources.loss.searchParams.get("path"), "figures/loss.png");
    assert.equal(sources.loss.searchParams.get("sessionId"), "s");
  });

  test("experiment images load from the project once the experiment's chat is deleted", async () => {
    const sources = await experimentImages([]);
    assert.equal(sources.plot.pathname, "/api/projects/p/files/file");
    assert.equal(sources.loss.pathname, "/api/projects/p/file/raw");
    assert.equal(sources.loss.searchParams.get("sessionId"), null);
  });

  test("experiment images keep the experiment's chat when its chats can't be listed", async () => {
    const sources = await experimentImages(undefined);
    assert.equal(sources.loss.searchParams.get("sessionId"), "s");
  });
});

describe("markdown file links", () => {
  interface LinkOptions { open?: boolean; resolveFilePath?: (path: string) => string | null }

  /** Renders `[label](target)` and returns its link element and the files a click opens. */
  async function link(target: string, { open = true, resolveFilePath }: LinkOptions = {}) {
    const opened: { path: string; line: number | undefined }[] = [];
    const onOpenFile = open ? (path: string, line?: number) => { opened.push({ path, line }); } : undefined;
    const { container } = await render(<Md text={`[label](${target})`} onOpenFile={onOpenFile} resolveFilePath={resolveFilePath} />);
    const element = container.querySelector("p")?.firstElementChild ?? null;
    if (element instanceof HTMLButtonElement) await act(() => element.click());
    return { element, opened };
  }

  test("local links dispatch native paths for PDF and other file types", async () => {
    for (const target of ["C:/report.pdf", "file:///C:/notes.txt", "file:///tmp/data.csv", "file:///tmp/plot.png"]) {
      const { element, opened } = await link(target, { resolveFilePath: (path) => `docs/${path}` });
      assert.equal(element?.tagName, "BUTTON", target);
      assert.deepEqual(opened.map(({ path }) => path), [nativeMarkdownPath(target)]);
    }
  });

  test("relative links keep document context and source-line citations", async () => {
    assert.deepEqual((await link("src/main.rs:42", { resolveFilePath: (path) => `docs/${path}` })).opened, [{ path: "docs/src/main.rs", line: 42 }]);
    assert.deepEqual((await link("C:/src/main.rs:42")).opened, [{ path: "C:/src/main.rs", line: 42 }]);
  });

  test("rejected, empty and handlerless file links cannot open duplicate tabs", async () => {
    for (const target of ["", "javascript:alert(1)", "vscode://file/a.txt", "file://server/share/a.pdf", "file:///tmp/%00", "file:///tmp/%ZZ"]) {
      const { element, opened } = await link(target);
      assert.equal(element?.tagName ?? "SPAN", "SPAN", target);
      assert.deepEqual(opened, []);
    }
    for (const target of ["C:/report.pdf", "file:///tmp/a.txt", "relative.txt"]) {
      assert.equal((await link(target, { open: false })).element?.tagName, "SPAN", target);
    }
    for (const target of ["https://example.com/a.pdf", "mailto:test@example.com", "//example.com/a.pdf"]) {
      const { element } = await link(target);
      assert.equal(element?.tagName, "A");
      assert.equal(element?.getAttribute("href"), target);
    }
  });
});

describe("annotation markdown", () => {
  test("escapes literal Markdown without changing ordinary prose", () => {
    assert.equal(escapeMarkdownText("plain *literal* [text]"), "plain \\*literal\\* \\[text\\]");
    assert.equal(escapeMarkdownText("# not a heading"), "\\# not a heading");
    assert.equal(escapeMarkdownText("$5 and $10 ~~sale~~\n-----"), "\\$5 and \\$10 \\~\\~sale\\~\\~\n\\-----");
    assert.equal(escapeMarkdownText("Result\n===\nOther\n--"), "Result\n\\===\nOther\n\\--");
  });

  test("code keeps raw characters and uses safe dynamic backtick fences", () => {
    assert.equal(inlineCodeMarkdown("a*b[0]"), "`a*b[0]`");
    assert.equal(inlineCodeMarkdown("use `x`"), "`` use `x` ``");
    assert.equal(inlineCodeMarkdown(" foo "), "`  foo  `");
    assert.equal(fencedCodeMarkdown("before ``` after"), "\n\n````\nbefore ``` after\n````\n\n");
  });

  test("list continuations and nesting align to the rendered marker width", () => {
    assert.equal(
      listItemMarkdown("100.", "First line\nSecond line\n- nested\n\nFinal paragraph"),
      "100. First line\n     Second line\n     - nested\n\n     Final paragraph",
    );
  });

  test("preserves semantic math and headings", () => {
    assert.equal(formatMath("x^2", false), "\\(x^2\\)");
    assert.equal(formatMath("x^2", true), "\n\n\\[\nx^2\n\\]\n\n");
    assert.equal(headingMarkdown("H3", "Result"), "### Result");
  });

  test("preserves ordered-list start and explicit item values", () => {
    assert.equal(
      orderedListMarkdown([
        { markdown: "Fifth" },
        { markdown: "Tenth", value: 10 },
        { markdown: "Eleventh" },
      ], 5),
      "5. Fifth\n10. Tenth\n11. Eleventh",
    );
  });

  test("emits valid pipe-table Markdown", () => {
    assert.equal(
      tableMarkdown([["A", "B"], ["1", "2"]], true),
      "| A | B |\n| --- | --- |\n| 1 | 2 |",
    );
  });

  test("legacy recovery never replaces semantic or mixed-content annotations", () => {
    assert.equal(shouldRecoverLegacyMath("The result is \\(x^2\\)."), false);
    assert.equal(isLegacyFingerprintMatch("x2", "theresultisx2"), false);
    assert.equal(isLegacyFingerprintMatch("qtheta0ct", "qtheta0ct"), true);
  });
});

describe("figures", () => {
  const figures = (text: string) => htmlTree(text, "figures");

  test("a standalone captioned image becomes a figure with a separate linked caption", () => {
    const tree = figures('![Performance plot](<figures/plot one.png> "Figure 1. Fewer samples. [Source, p. 6](https://www.alphaxiv.org/abs/1234)")');
    const figure = child(tree, 0);
    assert.equal(figure.tagName, "figure");
    const image = child(figure, 0);
    const caption = child(figure, 1);
    assert.equal(image.tagName, "img");
    assert.equal(image.properties?.src, "figures/plot%20one.png");
    assert.equal(image.properties?.alt, "Performance plot");
    assert.equal(image.properties?.title, undefined);
    assert.equal(caption.tagName, "figcaption");
    assert.equal(child(caption, 0).value, "Figure 1. Fewer samples. ");
    assert.equal(child(caption, 1).tagName, "a");
    assert.equal(child(caption, 1).properties?.href, "https://www.alphaxiv.org/abs/1234");
  });

  test("ordinary images and unrelated paragraphs remain ordinary Markdown", () => {
    for (const text of ["![Plot](plot.png)\n\nFigure 1: body text", 'Text ![Plot](plot.png "tooltip")']) {
      const tree = figures(text);
      assert.equal(child(tree, 0).tagName, "p");
      assert.equal(tree.children?.some((node) => node.tagName === "figure"), false);
    }
    assert.equal(child(figures('```md\n![Plot](plot.png "Caption")\n```'), 0).tagName, "pre");
  });

  test("numbered references open the matching inline image while paper citations stay external", () => {
    const tree = figures('[**Table 1**](https://www.alphaxiv.org/abs/1234) and [paper](https://www.alphaxiv.org/abs/1234)\n\n![Results](table1.png "Table 1. Results. [Source](https://www.alphaxiv.org/abs/1234)")');
    const reference = child(tree, 0, 0);
    const paper = child(tree, 0, 2);
    assert.equal(reference.properties?.["data-figure-src"], "table1.png");
    assert.equal(paper.properties?.["data-figure-src"], undefined);
    const local = child(figures("[Fig. 2](fig2.png)"), 0, 0);
    assert.equal(local.properties?.["data-figure-src"], undefined);
    assert.equal(local.properties?.href, "fig2.png");
    const ambiguous = figures("[Table 1](https://example.com/paper)\n\n![Table 1](a.png)\n\n![Table 1](b.png)");
    assert.equal(child(ambiguous, 0, 0).properties?.["data-figure-src"], undefined);
  });

  test("standalone HTML charts have a block figure container, including query URLs", () => {
    for (const url of ["chart.html", "chart.htm?version=2#plot"]) {
      const figure = child(figures(`![Interactive chart](${url})`), 0);
      assert.equal(figure.tagName, "figure");
      assert.equal(child(figure, 0).tagName, "img");
    }
    assert.equal(child(figures("Text ![chart](chart.html)"), 0).tagName, "p");
  });

  test("consecutive image previews form one carousel and keep file links outside it", () => {
    const tree = figures('![Base](base.svg)\n\n![SFT](sft.svg "SFT results")\n\n[Download base](base.svg)');
    const carousel = child(tree, 0);
    assert.equal(carousel.tagName, "image-carousel");
    const slides = carousel.children?.filter((node) => node.type === "element") ?? [];
    assert.equal(slides.length, 2);
    assert.equal(child(slides[1], 1).tagName, "figcaption");
    assert.equal(child(tree, tree.children!.length - 1, 0).properties?.href, "base.svg");
    const separate = figures("![Base](base.svg)\n\nExplanation.\n\n![SFT](sft.svg)");
    assert.equal(separate.children?.some((node) => node.tagName === "image-carousel"), false);
    const charts = figures("![A](a.html)\n\n![B](b.html)");
    assert.equal(charts.children?.some((node) => node.tagName === "image-carousel"), false);
  });
});

describe("KaTeX healing", () => {
  test("valid math is left alone", () => {
    assert.equal(healKatexSource("a^2+b^2", false, "escape"), "a^2+b^2");
  });

  test("double-escaped commands are repaired", () => {
    assert.equal(healKatexSource("\\\\frac{a}{b}", false, "escape"), "\\frac{a}{b}");
    assert.equal(healKatexSource("\\\\alpha+1", false, "escape"), "\\alpha+1");
  });

  test("a streamed tail closes its braces or drops the dangling token", () => {
    assert.equal(healKatexSource("\\frac{a}{b", false, "trim", true), "\\frac{a}{b}");
    assert.equal(healKatexSource("x^{2} + \\", false, "trim", true), "x^{2} + ");
    assert.equal(healKatexSource("x_", false, "trim", true), "x");
  });

  test("unparseable text is trimmed while streaming and kept as text once finished", () => {
    assert.equal(healKatexSource("a + \\notamacro{b}", false, "trim"), "a + ");
    assert.equal(healKatexSource("a + \\notamacro{b}", false, "escape"), "a + \\text{\\textbackslash{}notamacro\\{b\\}}");
  });
});

describe("live preview math", () => {
  // The editor's math scan must agree with remark-math on what renders as math.
  const latex = (text: string) => findMathTokens(text).map(({ latex: source, block }) => ({ latex: source, block }));

  test("inline and block spans read as math", () => {
    assert.deepEqual(latex("$x + y$"), [{ latex: "x + y", block: false }]);
    assert.deepEqual(latex("$$\nx^2\n$$"), [{ latex: "x^2", block: true }]);
    assert.deepEqual(latex("before $$x$$ after"), [{ latex: "x", block: false }]);
  });

  test("currency, escaped dollars and unterminated spans stay prose", () => {
    assert.deepEqual(latex("costs $5 and $10 total"), []);
    assert.deepEqual(latex("price \\$5 then \\$10"), []);
    assert.deepEqual(latex("half $x + y"), []);
  });

  test("boundary whitespace rejects a span but still consumes its delimiters", () => {
    assert.deepEqual(latex("$ x$"), []);
    assert.deepEqual(latex("$ x$ $y$"), [{ latex: "y", block: false }]);
  });

  test("a selection covering a span's text grows over its marks", () => {
    const grow = (anchor: number, head: number, doc = "say **bold** and [link](https://x.org)") => {
      const state = EditorState.create({ doc, selection: EditorSelection.single(anchor, head), extensions: markdownLanguage() });
      ensureSyntaxTree(state, doc.length);
      const { anchor: a, head: h } = selectionOverMarks(state).main;
      return doc.slice(Math.min(a, h), Math.max(a, h)) + (a > h ? " (backward)" : "");
    };

    assert.equal(grow(4, 10), "**bold**");
    assert.equal(grow(0, 10), "say **bold**");
    assert.equal(grow(10, 4), "**bold** (backward)");
    assert.equal(grow(6, 9), "bol");
    assert.equal(grow(18, 22), "[link](https://x.org)");
    assert.equal(grow(3, 7, "***bold***"), "***bold***");
  });
});

describe("markdown normalization", () => {
  test("renders citation URLs and removes unresolved internal references", () => {
    assert.equal(
      normalizeMarkdownForRendering("结果。\uE200cite\uE202turn421719view1\uE201"),
      "结果。",
    );
    assert.equal(
      normalizeMarkdownForRendering("Result. \uE200cite\uE202https://www.alphaxiv.org/pdf/2604.26417\uE201"),
      "Result. <https://www.alphaxiv.org/pdf/2604.26417>",
    );
    assert.equal(
      normalizeMarkdownForRendering("\uE200cite\uE202turn1view0\uE202https://example.org/a\uE202https://example.org/b\uE201"),
      "<https://example.org/a> <https://example.org/b>",
    );
  });

  test("hides incomplete citation markers while streaming", () => {
    const citation = "\uE200cite\uE202https://example.org/paper\uE201";
    for (let end = 1; end < citation.length; end += 1) {
      assert.equal(normalizeMarkdownForRendering(`Result. ${citation.slice(0, end)}`, { predictMath: true }), "Result. ");
    }
    assert.equal(normalizeMarkdownForRendering(`Result. ${citation}`, { predictMath: true }), "Result. <https://example.org/paper>");
    assert.equal(normalizeMarkdownForRendering("\uE200cider", { predictMath: true }), "\uE200cider");
  });

  test("leaves citation syntax in code and mention tags untouched", () => {
    const citation = "\uE200cite\uE202turn1view0\uE201";
    const markdown = `\`${citation}\`\n\n\`\`\`\n${citation}\n\`\`\`\n\n<file path="${citation}">`;
    assert.equal(normalizeMarkdownForRendering(markdown), markdown);
  });

  test("double-dollar math alone on a line becomes a display block", () => {
    assert.equal(normalizeMarkdownForRendering("Loss:\n\n$$x^2$$\n\nDone"), "Loss:\n\n$$\nx^2\n$$\n\nDone");
    assert.equal(normalizeMarkdownForRendering("\\[ E=mc^2 \\]"), "$$\n E=mc^2 \n$$");
    assert.equal(normalizeMarkdownForRendering("- item\n  $$y$$"), "- item\n  $$\n  y\n  $$");
  });

  test("math inside a sentence stays inline", () => {
    assert.equal(normalizeMarkdownForRendering("so $$x$$ holds"), "so $$x$$ holds");
    assert.equal(normalizeMarkdownForRendering("\\(x+y\\)"), "$$x+y$$");
  });

  test("math sharing a line with inline code or a tag stays inline", () => {
    assert.equal(normalizeMarkdownForRendering("$$x$$ `code`"), "$$x$$ `code`");
    assert.equal(normalizeMarkdownForRendering("`code` $$x$$"), "`code` $$x$$");
    assert.equal(normalizeMarkdownForRendering("`a`$$x$$\n$$y$$\n`b`"), "`a`$$x$$\n$$\ny\n$$\n`b`");
  });
});
