import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const ui = fileURLToPath(new URL("..", import.meta.url));

test("lint reports a rejection handler that does nothing, and only that", async () => {
  const dir = await mkdtemp(join(tmpdir(), "orx-oxlint-"));
  try {
    const file = join(dir, "handlers.ts");
    await writeFile(file, [
      "export function handlers(p: Promise<number>) {",
      "  p.catch(() => {});",
      "  p.then(() => 1, function () {});",
      "  p.catch((error) => { console.error(error); });",
      "  p.then(() => 1, () => null);",
      "}",
      "",
    ].join("\n"));
    const result = spawnSync(process.execPath, [join(ui, "node_modules/oxlint/bin/oxlint"), "-c", "oxlint.config.ts", "--deny-warnings", "--format", "json", file], { cwd: ui, encoding: "utf8" });
    assert.notEqual(result.status, 0, result.stderr);
    const lines = JSON.parse(result.stdout).diagnostics
      .filter((d) => d.code === "local(no-empty-catch-callback)")
      .map((d) => d.labels[0].span.line);
    assert.deepEqual(lines.sort(), [2, 3]);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});
