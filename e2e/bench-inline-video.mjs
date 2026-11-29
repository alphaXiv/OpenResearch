// Run with: node e2e/bench-inline-video.mjs /path/to/clip.mp4
// Measures idle network cost, click-to-first-frame latency, and 50%-duration seek latency
// across preload="metadata", preload="none", and hover-warmed preload.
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
  const mode = url.searchParams.get("mode") ?? "none";
  const preload = mode === "metadata" ? "metadata" : "none";
  res.writeHead(200, { "Content-Type": "text/html; charset=utf-8" }).end(`
    <!doctype html><meta charset="utf-8"><title>Inline video preload benchmark</title>
    <button id="play">Play first clip</button>
    <button id="seek">Seek 50%</button>
    ${Array.from({ length: count }, (_, i) =>
      `<video muted controls playsinline width="320" height="180" preload="${preload}"><source src="/clip.mp4?i=${i}"></video>`).join("")}
    <script>
      const video = document.querySelector("video");
      if (${JSON.stringify(mode)} === "hover") {
        video.addEventListener("pointerenter", () => { video.preload = "metadata"; }, { once: true });
      }
      document.getElementById("play").onclick = () => {
        const start = performance.now();
        window.firstFrame = new Promise((resolve, reject) => {
          video.requestVideoFrameCallback(() => resolve(performance.now() - start));
          video.play().catch(reject);
        });
      };
      document.getElementById("seek").onclick = () => {
        const start = performance.now();
        window.seekDone = new Promise((resolve, reject) => {
          video.addEventListener("seeked", () => resolve(performance.now() - start), { once: true });
          video.addEventListener("error", reject, { once: true });
          video.currentTime = (video.duration || 10) * 0.5;
        });
      };
    </script>`);
});
await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));

const modes = ["metadata", "none", "hover"];
let browser;
try {
  browser = await chromium.launch({ channel: "chrome" });
  const results = Object.fromEntries(modes.map(m => [m, []]));
  for (let round = 0; round < rounds; round++) {
    for (let offset = 0; offset < modes.length; offset++) {
      const mode = modes[(round + offset) % modes.length];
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
        await page.goto(`http://127.0.0.1:${server.address().port}/?mode=${mode}`, { waitUntil: "domcontentloaded" });
        await new Promise(resolve => setTimeout(resolve, 1_500));
        const idle = { requests: ids.size, bytes };
        if (mode === "hover") {
          await page.locator("video").first().dispatchEvent("pointerenter");
          await new Promise(resolve => setTimeout(resolve, 150));
        }
        await page.locator("#play").click();
        const firstFrameMs = await page.evaluate(() => Promise.race([
          window.firstFrame,
          new Promise((_, reject) => setTimeout(() => reject(new Error("No video frame in five seconds")), 5_000)),
        ]));
        await page.locator("#seek").click();
        const seekMs = await page.evaluate(() => Promise.race([
          window.seekDone,
          new Promise((_, reject) => setTimeout(() => reject(new Error("Seek timed out")), 5_000)),
        ]));
        results[mode].push({
          ...idle,
          firstFrameMs: Math.round(firstFrameMs * 10) / 10,
          seekMs: Math.round(seekMs * 10) / 10,
        });
      } finally {
        await page.close();
      }
    }
  }
  const median = (arr, key) => {
    const sorted = [...arr].map(x => x[key]).sort((a, b) => a - b);
    return sorted[Math.floor(sorted.length / 2)];
  };
  const summary = Object.fromEntries(modes.map(m => [m, {
    medianIdleRequests: median(results[m], "requests"),
    medianIdleBytes: median(results[m], "bytes"),
    medianFirstFrameMs: median(results[m], "firstFrameMs"),
    medianSeekMs: median(results[m], "seekMs"),
  }]));
  console.log(JSON.stringify({ browser: browser.version(), clipBytes: size, videos: count, rounds, idleMs: 1500, summary, results }, null, 2));
} finally {
  await browser?.close();
  server.close();
}