import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const ui = fileURLToPath(new URL("..", import.meta.url));

test("lint reports typeof on a literal key, and only that", async () => {
  const dir = await mkdtemp(join(tmpdir(), "orx-oxlint-"));
  try {
    const file = join(dir, "probes.ts");
    await writeFile(file, [
      "export function probes(value: Record<string, unknown>, key: string, list: unknown[]) {",
      "  return [",
      "    typeof value[\"name\"],",
      "    typeof list[0],",
      "    typeof value.name,",
      "    typeof value[key],",
      "  ];",
      "}",
      "",
    ].join("\n"));
    const result = spawnSync(process.execPath, [join(ui, "node_modules/oxlint/bin/oxlint"), "-c", "oxlint.config.ts", "--deny-warnings", "--format", "json", file], { cwd: ui, encoding: "utf8" });
    assert.notEqual(result.status, 0, result.stderr);
    const lines = JSON.parse(result.stdout).diagnostics
      .filter((d) => d.code === "local(no-typeof-literal-key)")
      .map((d) => d.labels[0].span.line);
    assert.deepEqual(lines.sort(), [3, 4]);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});
