// Run with: node e2e/bench-inline-video.mjs /path/to/clip.mp4
// This isolates Chrome's native media loading from transcript rendering and backend latency.
import { createReadStream } from "node:fs";
import { stat } from "node:fs/promises";
import { createServer } from "node:http";
import { chromium } from "@playwright/test";

const clip = process.argv[2];
if (!clip) throw new Error("Pass a local MP4 fixture path.");
const { size } = await stat(clip);
const count = 12;
const rounds = 7;
const server = createServer((req, res) => {
  const url = new URL(req.url, "http://localhost");
  if (url.pathname === "/clip.mp4") {
    const range = /^bytes=(\d+)-(\d*)$/.exec(req.headers.range ?? "");
    const start = range ? Number(range[1]) : 0;
    const end = Math.min(range?.[2] ? Number(range[2]) : size - 1, size - 1);
    if (start > end) {
      res.writeHead(416, { "Content-Range": `bytes */${size}` }).end();
      return;
    }
    res.writeHead(range ? 206 : 200, {
      "Content-Type": "video/mp4",
      "Accept-Ranges": "bytes",
      "Content-Length": end - start + 1,
      "Cache-Control": "no-store",
      ...(range ? { "Content-Range": `bytes ${start}-${end}/${size}` } : {}),
    });
    const stream = createReadStream(clip, { start, end });
    res.on("close", () => stream.destroy());
    stream.on("error", error => res.destroy(error)).pipe(res);
    return;
  }
  const preload = url.searchParams.get("preload") === "metadata" ? "metadata" : "none";
  res.writeHead(200, { "Content-Type": "text/html; charset=utf-8" }).end(`
    <!doctype html><meta charset="utf-8"><title>Inline video preload benchmark</title>
    <button>Play first clip</button>
    ${Array.from({ length: count }, (_, i) =>
      `<video muted controls playsinline width="320" height="180" preload="${preload}"><source src="/clip.mp4?i=${i}"></video>`).join("")}
    <script>
      document.querySelector("button").onclick = () => {
        const video = document.querySelector("video");
        const start = performance.now();
        window.firstFrame = new Promise((resolve, reject) => {
          video.requestVideoFrameCallback(() => resolve(performance.now() - start));
          video.play().catch(reject);
        });
      };
    </script>`);
});
await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));

let browser;
try {
  browser = await chromium.launch({ channel: "chrome" });
  const results = { metadata: [], none: [] };
  for (let round = 0; round < rounds; round++) {
    for (const preload of round % 2 ? ["none", "metadata"] : ["metadata", "none"]) {
      const page = await browser.newPage();
      try {
        const session = await page.context().newCDPSession(page);
        const ids = new Set();
        let bytes = 0;
        session.on("Network.requestWillBeSent", event => {
          if (new URL(event.request.url).pathname === "/clip.mp4") ids.add(event.requestId);
        });
        session.on("Network.dataReceived", event => {
          if (ids.has(event.requestId)) bytes += event.dataLength;
        });
        await session.send("Network.enable");
        await session.send("Network.setCacheDisabled", { cacheDisabled: true });
        await page.goto(`http://127.0.0.1:${server.address().port}/?preload=${preload}`, { waitUntil: "domcontentloaded" });
        // Fixed observation window for pre-click requests, not a readiness wait.
        await new Promise(resolve => setTimeout(resolve, 1_500));
        const idle = { requests: ids.size, bytes };
        await page.getByRole("button", { name: "Play first clip" }).click();
        const firstFrameMs = await page.evaluate(() => Promise.race([
          window.firstFrame,
          new Promise((_, reject) => setTimeout(() => reject(new Error("No video frame in five seconds")), 5_000)),
        ]));
        results[preload].push({ ...idle, firstFrameMs: Math.round(firstFrameMs * 10) / 10 });
      } finally {
        await page.close();
      }
    }
  }
  console.log(JSON.stringify({ browser: browser.version(), clipBytes: size, videos: count, rounds, idleMs: 1500, results }, null, 2));
} finally {
  await browser?.close();
  server.close();
}
