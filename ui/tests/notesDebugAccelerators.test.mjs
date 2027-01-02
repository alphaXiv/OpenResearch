import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import {
  capTelemetryPayload,
  clearNotesTelemetry,
  formatDebugProvenance,
  getNotesTelemetrySnapshot,
  recordHttpFailure,
  recordNotesTelemetryEvent,
  recordSseDisconnect,
  sanitizeTelemetryText,
} from "../src/notes/debugTelemetry.ts";
import { preservePluginPendingBlocks } from "../src/notes/pluginRegistry.ts";
import { registerNotePlugin, unregisterNotePlugin } from "../src/notes/pluginRegistry.ts";
import { ensureBuiltinNotePluginsRegistered } from "../src/notes/plugins/index.ts";
import { searchKnowledgeNotes } from "../src/notes/notesStore.ts";

const mcpServerPath = fileURLToPath(new URL("../src/notes/mcp-server.mjs", import.meta.url));
const atlasPath = fileURLToPath(new URL("../src/notes/NOTE_WIDGET_ATLAS.json", import.meta.url));
const repoRoot = fileURLToPath(new URL("../..", import.meta.url));

/**
 * @param {unknown} val
 * @returns {Record<string, unknown>}
 */
function asObj(val) {
  assert.ok(val && typeof val === "object" && !Array.isArray(val));
  /** @type {Record<string, unknown>} */
  const out = {};
  for (const [k, v] of Object.entries(val)) out[k] = v;
  return out;
}

/** @param {string} raw */
function parseJsonObj(raw) {
  /** @type {unknown} */
  const parsed = JSON.parse(raw);
  return asObj(parsed);
}

/** @param {unknown} val @returns {string[]} */
function asStringList(val) {
  if (!Array.isArray(val)) return [];
  /** @type {string[]} */
  const out = [];
  for (const item of val) {
    if (typeof item === "string") out.push(item);
  }
  return out;
}

void test("debugTelemetry keeps a 20-slot sanitized ring buffer and caps provenance strictly under 10KB", () => {
  clearNotesTelemetry();
  for (let i = 0; i < 25; i += 1) {
    recordNotesTelemetryEvent(
      "console.error",
      `err-${i} Bearer sk-secret1234567890abcdef data:image/png;base64,AAAAAAAAAAAAAAAAAAAAAA==`,
    );
  }
  const snap = getNotesTelemetrySnapshot();
  assert.equal(snap.length, 20);
  assert.ok(snap[0].message.startsWith("err-5"));
  assert.ok(!snap[0].message.includes("sk-secret1234567890abcdef"));
  assert.ok(!snap[0].message.includes("AAAAAAAAAAAAAAAAAAAAAA=="));
  assert.ok(snap[0].message.includes("[redacted]"));
  assert.ok(snap[0].message.includes("[base64-omitted]"));

  recordHttpFailure("http://localhost:4791/api/test?token=mysecretvalue123", 502, "POST");
  recordSseDisconnect("/__notes/events", "closed");
  const latest = getNotesTelemetrySnapshot();
  assert.equal(latest.at(-2)?.kind, "http.error");
  assert.ok(!latest.at(-2)?.message.includes("mysecretvalue123"));
  assert.equal(latest.at(-1)?.kind, "sse.disconnect");

  assert.ok(capTelemetryPayload("x".repeat(20_000)).length < 10_000);
  const provenance = formatDebugProvenance({
    route: "/projects/p1/tasks/t1?notes=open",
    noteId: "note_1",
    componentId: "bug-ledger",
    blockId: "blk_1",
    container: "1280x720",
    error: sanitizeTelemetryText("boom sk-secret1234567890abcdef"),
  });
  assert.ok(provenance.includes("route=/projects/p1/tasks/t1?notes=open"));
  assert.ok(provenance.includes("componentId=bug-ledger"));
  assert.ok(provenance.includes("recentErrors:"));
  assert.ok(provenance.length < 10_000);
});

void test("pluginRegistry preservePluginPendingBlocks dispatches dynamically registered extension merge hook", () => {
  ensureBuiltinNotePluginsRegistered();
  registerNotePlugin({
    id: "dynamic-merge-ext",
    name: "Dynamic Merge Ext",
    layer: 2,
    preservePendingBlocks: (baseBlocks, draftBlocks, remoteBlocks) => {
      const baseProps = asObj(baseBlocks[0]?.props);
      const draftProps = asObj(draftBlocks[0]?.props);
      const remoteProps = asObj(remoteBlocks[0]?.props);
      return [
        {
          id: remoteBlocks[0]?.id ?? "blk-1",
          type: "widget",
          props: {
            componentId: "dynamic-ext",
            localField: draftProps.localField ?? baseProps.localField ?? "",
            remoteField: remoteProps.remoteField ?? baseProps.remoteField ?? "",
          },
        },
      ];
    },
  });
  const baseBlock = { id: "blk-1", type: "widget", props: { componentId: "dynamic-ext", localField: "base", remoteField: "v1" } };
  const draftBlock = { id: "blk-1", type: "widget", props: { componentId: "dynamic-ext", localField: "local-edit", remoteField: "v1" } };
  const remoteBlock = { id: "blk-1", type: "widget", props: { componentId: "dynamic-ext", localField: "base", remoteField: "v2" } };
  const merged = preservePluginPendingBlocks([baseBlock], [draftBlock], [remoteBlock]);
  assert.equal(merged.length, 1);
  assert.equal(asObj(merged[0]?.props).localField, "local-edit");
  assert.equal(asObj(merged[0]?.props).remoteField, "v2");
  unregisterNotePlugin("dynamic-merge-ext");
});

void test("mcp-server bug CLI (both --cli and direct mode) atomically updates a single bug ledger issue", () => {
  const dir = mkdtempSync(join(tmpdir(), "orx-note-bugcli-"));
  try {
    const stateFile = join(dir, "notion-notes-dev.json");
    writeFileSync(
      stateFile,
      JSON.stringify({
        version: 1,
        folders: [],
        notes: [
          {
            id: "note_bug",
            title: "Bug Ledger Test",
            updatedAt: 1000,
            blocks: [
              {
                id: "blk_ledger",
                type: "widget",
                props: {
                  componentId: "bug-ledger",
                  propsJson: JSON.stringify({
                    issues: [
                      { id: "BUG-1", parentId: null, title: "Initial bug", status: "待处理", priority: "normal", tags: ["ui"] },
                      { id: "BUG-2", parentId: null, title: "Other bug", status: "待处理", priority: "low" },
                    ],
                  }),
                },
                children: [],
              },
            ],
          },
        ],
      }),
    );

    /** @param {string[]} cliArgs */
    const runCli = (...cliArgs) =>
      execFileSync(process.execPath, [mcpServerPath, "--cli", ...cliArgs], {
        env: { ...process.env, ORX_NOTES_STATE_DIR: dir },
        encoding: "utf8",
      });

    /** @param {string[]} cliArgs */
    const runDirect = (...cliArgs) =>
      execFileSync(process.execPath, [mcpServerPath, ...cliArgs], {
        env: { ...process.env, ORX_NOTES_STATE_DIR: dir },
        encoding: "utf8",
      });

    assert.equal(parseJsonObj(runDirect("bug", "ls", "--json")).count, 2);
    assert.ok(runDirect("--help").includes("orx-note"));
    assert.equal(parseJsonObj(runCli("bug", "ls", "--json")).count, 2);

    const patchOut = parseJsonObj(
      runDirect(
        "bug",
        "patch",
        "BUG-1",
        "--note",
        "note_bug",
        "--block",
        "blk_ledger",
        "--status",
        "进行中",
        "--priority",
        "urgent",
        "--add-tag",
        "p0",
        "--debug",
        "findings=reproduced cleanly",
        "--note-text",
        "investigated root cause",
      ),
    );
    assert.equal(patchOut.ok, true);
    const patched = asObj(patchOut.issue);
    assert.equal(patched.status, "进行中");
    assert.equal(patched.priority, "urgent");
    assert.deepEqual(patched.tags, ["ui", "p0"]);
    assert.equal(asObj(patched.debug).findings, "reproduced cleanly");

    const attachOut = parseJsonObj(
      runDirect("bug", "attach", "BUG-1", "--src", "/__notes/assets/shot.png", "--caption", "before fix"),
    );
    const attachedIssue = asObj(attachOut.issue);
    assert.ok(Array.isArray(attachedIssue.evidence) && attachedIssue.evidence.length === 1);
    assert.equal(asObj(parseJsonObj(runDirect("bug", "show", "BUG-1")).issue).status, "进行中");
    assert.equal(asObj(parseJsonObj(runCli("bug", "show", "BUG-2")).issue).status, "待处理");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

void test("NOTE_WIDGET_ATLAS.json is valid and references existing Note files across core layers", () => {
  const atlas = parseJsonObj(readFileSync(atlasPath, "utf8"));
  assert.equal(atlas.version, 1);
  assert.ok(Array.isArray(atlas.hostIntegration) && atlas.hostIntegration.length >= 4);
  for (const h of atlas.hostIntegration) {
    const rec = asObj(h);
    assert.ok(typeof rec.file === "string" && existsSync(resolve(repoRoot, rec.file)), `missing host file ${String(rec.file)}`);
  }
  assert.ok(Array.isArray(atlas.widgets) && atlas.widgets.length >= 6);
  const ids = new Set();
  for (const w of atlas.widgets) {
    const rec = asObj(w);
    ids.add(rec.id);
    assert.ok(typeof rec.sourceFile === "string" && existsSync(resolve(repoRoot, rec.sourceFile)), `missing ${String(rec.sourceFile)}`);
    for (const mf of asStringList(rec.modelFiles)) {
      assert.ok(existsSync(resolve(repoRoot, mf)), `missing ${mf}`);
    }
    for (const tf of asStringList(rec.testFiles)) {
      assert.ok(existsSync(resolve(repoRoot, tf)), `missing ${tf}`);
    }
  }
  assert.ok(ids.has("extension-runtime"));
  assert.ok(ids.has("paper-card"));
  assert.ok(ids.has("debug-telemetry"));
  assert.ok(ids.has("mcp-cli-plugins"));
});


void test("searchKnowledgeNotes returns matchedBlockId for hits nested inside collapsed toggle blocks", () => {
  const hits = searchKnowledgeNotes(
    [
      {
        id: "n-toggle",
        title: "Toggle Tree",
        folderId: null,
        updatedAt: 100,
        blocks: [
          {
            id: "outer-toggle",
            type: "toggleListItem",
            content: [{ type: "text", text: "Collapsed Root" }],
            children: [
              {
                id: "inner-hit",
                type: "paragraph",
                content: [{ type: "text", text: "Secret needle inside toggle" }],
              },
            ],
          },
        ],
      },
    ],
    "needle",
  );
  assert.equal(hits.length, 1);
  assert.equal(hits[0].note.id, "n-toggle");
  assert.equal(hits[0].matchedBlockId, "inner-hit");
  assert.ok(hits[0].snippet?.includes("needle"));
});

void test("mcp-server plugin CLI manages install (file + catalog id), disable, enable, ls, and remove", () => {
  const dir = mkdtempSync(join(tmpdir(), "orx-note-plugincli-"));
  try {
    const pkgFile = join(dir, "hello-ext.orxplugin");
    writeFileSync(
      pkgFile,
      JSON.stringify({
        format: "orxplugin/v1",
        manifest: { id: "hello-ext", name: "Hello Ext", version: "1.0.2" },
        entryJs: "export default () => ({ id: 'hello-ext', name: 'Hello Ext', layer: 2 });",
      }),
      "utf8",
    );
    const catalogDir = join(dir, "catalog");
    mkdirSync(catalogDir, { recursive: true });
    writeFileSync(
      join(catalogDir, "task-ledger.orxplugin"),
      JSON.stringify({
        format: "orxplugin/v1",
        manifest: { id: "task-ledger", name: "task 列表", version: "2.0.0" },
        entryJs: "export default { id: 'task-ledger', name: 'task 列表', layer: 2 };",
      }),
      "utf8",
    );
    const run = (/** @type {string[]} */ args) => {
      const out = execFileSync(process.execPath, [mcpServerPath, ...args], {
        env: { ...process.env, ORX_NOTES_STATE_DIR: dir, ORX_NOTES_CATALOG_DIR: catalogDir },
        encoding: "utf8",
      });
      return parseJsonObj(out);
    };

    const instFile = run(["plugin", "install", pkgFile]);
    assert.equal(instFile.ok, true);
    assert.equal(instFile.id, "hello-ext");

    const instCat = run(["plugin", "install", "task-ledger"]);
    assert.equal(instCat.ok, true);
    assert.equal(instCat.id, "task-ledger");

    const dis = run(["plugin", "disable", "hello-ext"]);
    assert.equal(dis.ok, true);
    assert.equal(dis.enabled, false);

    const ls = run(["plugin", "ls", "--json"]);
    assert.ok(Array.isArray(ls.installed));
    assert.equal(ls.installed.length, 2);
    /** @type {unknown} */
    let helloRow = null;
    for (const row of /** @type {unknown[]} */ (ls.installed)) {
      if (asObj(asObj(row).manifest).id === "hello-ext") helloRow = row;
    }
    assert.equal(asObj(helloRow).enabled, false);

    const en = run(["plugin", "enable", "hello-ext"]);
    assert.equal(en.ok, true);
    assert.equal(en.enabled, true);

    const rm = run(["plugin", "remove", "hello-ext"]);
    assert.equal(rm.ok, true);
    const lsAfter = run(["plugin", "ls", "--json"]);
    assert.ok(Array.isArray(lsAfter.installed));
    assert.equal(lsAfter.installed.length, 1);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
