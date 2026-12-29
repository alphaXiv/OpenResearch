import { readFile } from "node:fs/promises";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { gzipSync } from "node:zlib";

const scriptDir = dirname(fileURLToPath(import.meta.url));
const uiDir = resolve(scriptDir, "..");
const distDir = resolve(uiDir, "dist");
const MAX_ENTRY_RAW_KB = 5000;
const MAX_ENTRY_GZIP_KB = 1600;

async function main() {
  const indexHtml = await readFile(resolve(distDir, "index.html"), "utf8");
  const match = /<script\s+type="module"[^>]*\ssrc="\/([^"]+\.js)"/.exec(indexHtml);
  if (!match) {
    console.error("Bundle size check failed: could not locate entry script in dist/index.html.");
    process.exitCode = 1;
    return;
  }

  const entryRelative = match[1];
  const entryBuffer = await readFile(resolve(distDir, entryRelative));
  const rawKb = entryBuffer.byteLength / 1000;
  const gzipKb = gzipSync(entryBuffer).byteLength / 1000;

  const violations = [];
  if (rawKb > MAX_ENTRY_RAW_KB) {
    violations.push(`raw size ${rawKb.toFixed(2)} kB exceeds ${MAX_ENTRY_RAW_KB} kB`);
  }
  if (gzipKb > MAX_ENTRY_GZIP_KB) {
    violations.push(`gzipped size ${gzipKb.toFixed(2)} kB exceeds ${MAX_ENTRY_GZIP_KB} kB`);
  }

  if (violations.length > 0) {
    console.error(`Bundle size check failed for ${entryRelative}:`);
    for (const violation of violations) {
      console.error(`  - ${violation}`);
    }
    process.exitCode = 1;
    return;
  }

  console.info(
    `Bundle size check passed (${entryRelative}: ${rawKb.toFixed(2)} kB raw, ${gzipKb.toFixed(2)} kB gzipped; limits: ${MAX_ENTRY_RAW_KB} kB raw, ${MAX_ENTRY_GZIP_KB} kB gzipped).`,
  );
}

if (resolve(process.argv[1] ?? "") === fileURLToPath(import.meta.url)) await main();
