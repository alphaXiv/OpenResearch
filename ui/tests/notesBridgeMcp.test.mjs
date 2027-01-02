import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const mcpServerPath = fileURLToPath(new URL("../src/notes/mcp-server.mjs", import.meta.url));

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

/**
 * @param {unknown} val
 * @returns {unknown[]}
 */
function asArr(val) {
  assert.ok(Array.isArray(val));
  return val;
}

/**
 * @param {unknown} val
 * @returns {string}
 */
function asStr(val) {
  assert.equal(typeof val, "string");
  return val;
}

/** @param {string} raw */
function parseJsonObj(raw) {
  /** @type {unknown} */
  const parsed = JSON.parse(raw);
  return asObj(parsed);
}

/**
 * @param {Record<string, unknown>} rpcRes
 * @returns {Record<string, unknown>}
 */
function mcpResult(rpcRes) {
  return asObj(rpcRes.result);
}

/**
 * @param {Record<string, unknown>} rpcRes
 * @returns {string}
 */
function mcpFirstText(rpcRes) {
  const content = asArr(mcpResult(rpcRes).content);
  return asStr(asObj(content[0]).text);
}

/**
 * @param {Record<string, string>} env
 * @param {import("node:test").TestContext} t
 */
function spawnMcpStdio(env, t) {
  const child = spawn(process.execPath, ["--disable-warning=ExperimentalWarning", mcpServerPath], {
    env: { ...process.env, ...env },
    stdio: ["pipe", "pipe", "pipe"],
  });
  t.after(() => {
    if (!child.killed) child.kill();
  });
  /** @type {Map<number, (msg: Record<string, unknown>) => void>} */
  const pending = new Map();
  let stdoutBuf = "";
  child.stdout.on("data", (chunk) => {
    stdoutBuf += Buffer.isBuffer(chunk) ? chunk.toString("utf8") : String(chunk);
    let nl;
    while ((nl = stdoutBuf.indexOf("\n")) !== -1) {
      const line = stdoutBuf.slice(0, nl).trim();
      stdoutBuf = stdoutBuf.slice(nl + 1);
      if (!line) continue;
      const msg = parseJsonObj(line);
      if (typeof msg.id === "number") {
        const resolve = pending.get(msg.id);
        if (resolve) {
          pending.delete(msg.id);
          resolve(msg);
        }
      }
    }
  });
  let seq = 1;
  /**
   * @param {string} method
   * @param {Record<string, unknown>} params
   * @returns {Promise<Record<string, unknown>>}
   */
  const rpc = (method, params) =>
    new Promise((resolve, reject) => {
      const id = seq++;
      const timer = setTimeout(() => reject(new Error(`MCP RPC timeout: ${method}`)), 8_000);
      timer.unref();
      pending.set(id, (msg) => {
        clearTimeout(timer);
        resolve(msg);
      });
      child.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", id, method, params })}\n`);
    });
  return { child, rpc };
}

/** @param {import("node:test").TestContext} t */
function createIsolatedEnv(t) {
  const dir = mkdtempSync(join(tmpdir(), "orx-notes-mcp-"));
  const componentsDir = join(dir, "components");
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  return {
    dir,
    componentsDir,
    stateFile: join(dir, "notion-notes-dev.json"),
    env: { ORX_NOTES_STATE_DIR: dir, ORX_NOTES_COMPONENTS_DIR: componentsDir },
  };
}

void test("plugin-modular MCP exposes core, widget, ledger, paper/clip, and slidev packs cleanly", async (t) => {
  const { dir, stateFile, env } = createIsolatedEnv(t);
  const mcp = spawnMcpStdio(env, t);
  const init = await mcp.rpc("initialize", { protocolVersion: "2024-11-05" });
  assert.equal(asObj(mcpResult(init).serverInfo).name, "openresearch-notes");

  const listRes = await mcp.rpc("tools/list", {});
  const names = new Set(asArr(mcpResult(listRes).tools).map((item) => asStr(asObj(item).name)));
  for (const expected of [
    "list_notes",
    "get_note",
    "search_notes",
    "create_note",
    "update_note_title",
    "delete_note",
    "append_blocks",
    "update_block",
    "delete_block",
    "move_note_folder",
    "list_folders",
    "create_folder",
    "list_components",
    "get_component",
    "save_component",
    "create_or_update_component",
    "delete_component",
    "insert_widget_in_note",
    "insert_component_into_note",
    "update_widget_in_note",
    "patch_bug_ledger_issue",
    "insert_paper_card",
    "clip_url_to_note",
    "slidev_create",
    "slidev_get",
    "slidev_update_slide",
    "slidev_insert_slide",
  ]) {
    assert.ok(names.has(expected), `missing tool in tools/list: ${expected}`);
  }

  // Folder + Note + Block CRUD lifecycle
  const folder = parseJsonObj(mcpFirstText(await mcp.rpc("tools/call", { name: "create_folder", arguments: { name: "Lab Notes" } })));
  assert.equal(folder.ok, true);
  const folderId = asStr(asObj(folder.folder).id);

  const created = parseJsonObj(mcpFirstText(await mcp.rpc("tools/call", {
    name: "create_note",
    arguments: { title: "Plugin Architecture", folderId, text: "Initial block text" },
  })));
  assert.equal(created.ok, true);
  const noteId = asStr(created.noteId);

  const folders = parseJsonObj(mcpFirstText(await mcp.rpc("tools/call", { name: "list_folders", arguments: {} })));
  assert.equal(folders.count, 1);
  assert.equal(asObj(asArr(folders.folders)[0]).noteCount, 1);

  const renamed = parseJsonObj(mcpFirstText(await mcp.rpc("tools/call", {
    name: "update_note_title",
    arguments: { noteId, title: "Plugin Architecture v2" },
  })));
  assert.equal(renamed.title, "Plugin Architecture v2");

  const appended = parseJsonObj(mcpFirstText(await mcp.rpc("tools/call", {
    name: "append_blocks",
    arguments: { noteId, text: "Second paragraph", callout: true, icon: "🚀" },
  })));
  assert.equal(appended.ok, true);
  const calloutId = asStr(appended.blockId);

  const patched = parseJsonObj(mcpFirstText(await mcp.rpc("tools/call", {
    name: "update_block",
    arguments: { noteId, blockId: calloutId, oldText: "Second", newText: "Updated" },
  })));
  assert.equal(patched.replacements, 1);

  const searched = parseJsonObj(mcpFirstText(await mcp.rpc("tools/call", {
    name: "search_notes",
    arguments: { query: "Updated paragraph" },
  })));
  assert.equal(searched.count, 1);
  assert.equal(asObj(asArr(searched.hits)[0]).noteId, noteId);

  // Paper card + Web clip + Slidev deck (including --- markdown split & revision CAS)
  const paper = parseJsonObj(mcpFirstText(await mcp.rpc("tools/call", {
    name: "insert_paper_card",
    arguments: { noteId, paperId: "2404.09526", title: "Diffusion Policy" },
  })));
  assert.equal(paper.ok, true);

  const clip = parseJsonObj(mcpFirstText(await mcp.rpc("tools/call", {
    name: "clip_url_to_note",
    arguments: { noteId, input: "https://github.com/huggingface/lerobot", title: "LeRobot" },
  })));
  assert.equal(clip.sourceKind, "github");

  const deck = parseJsonObj(mcpFirstText(await mcp.rpc("tools/call", {
    name: "slidev_create",
    arguments: { noteId, title: "Weekly Sync", markdown: "# Slide 1\n\nIntro\n---\n# Slide 2\n\nResults" },
  })));
  assert.equal(deck.ok, true);
  assert.equal(deck.slideCount, 2);
  const deckBlockId = asStr(deck.blockId);
  const rev1 = asStr(deck.revision);

  const slide2 = parseJsonObj(mcpFirstText(await mcp.rpc("tools/call", {
    name: "slidev_get",
    arguments: { noteId, blockId: deckBlockId, number: 2 },
  })));
  assert.ok(asStr(asObj(slide2.slide).markdown).includes("Slide 2"));

  const slideUpdated = parseJsonObj(mcpFirstText(await mcp.rpc("tools/call", {
    name: "slidev_update_slide",
    arguments: { noteId, blockId: deckBlockId, revision: rev1, number: 2, patch: { markdown: "# Slide 2\n\nUpdated metrics", layout: "metric" } },
  })));
  assert.equal(slideUpdated.ok, true);
  const rev2 = asStr(slideUpdated.revision);
  assert.notEqual(rev2, rev1);

  // Stale revision must fail cleanly
  const staleSlide = await mcp.rpc("tools/call", {
    name: "slidev_insert_slide",
    arguments: { noteId, blockId: deckBlockId, revision: rev1, number: 3, slide: { markdown: "# Stale" } },
  });
  assert.equal(mcpResult(staleSlide).isError, true);

  const insertedSlide = parseJsonObj(mcpFirstText(await mcp.rpc("tools/call", {
    name: "slidev_insert_slide",
    arguments: { noteId, blockId: deckBlockId, revision: rev2, number: 3, slide: { markdown: "# Slide 3\n\nConclusion" } },
  })));
  assert.equal(insertedSlide.slideCount, 3);

  // Pure-JSON history snapshot was created in Rust-compatible notes-history/<noteId>.json format
  const histPath = join(dir, "notes-history", `${noteId}.json`);
  assert.equal(existsSync(histPath), true);
  /** @type {unknown} */
  const histParsed = JSON.parse(readFileSync(histPath, "utf8"));
  const snaps = asArr(histParsed);
  assert.ok(snaps.length >= 1);
  const firstSnap = asObj(snaps[0]);
  assert.equal(firstSnap.noteId, noteId);
  assert.equal(typeof firstSnap.contentHash, "string");
  assert.equal(typeof firstSnap.blockCount, "number");

  // Delete block + soft-delete note
  const delBlk = parseJsonObj(mcpFirstText(await mcp.rpc("tools/call", { name: "delete_block", arguments: { noteId, blockId: calloutId } })));
  assert.equal(delBlk.action, "deleted");
  const delNote = parseJsonObj(mcpFirstText(await mcp.rpc("tools/call", { name: "delete_note", arguments: { noteId } })));
  assert.equal(delNote.permanent, false);
  assert.equal(existsSync(stateFile), true);
});

void test("atomic stale-lock takeover serializes concurrent CLI + MCP contenders without losing writes", async (t) => {
  const { dir, stateFile, env } = createIsolatedEnv(t);
  const lockFile = join(dir, ".notes-state.lock");
  writeFileSync(stateFile, JSON.stringify({ schemaMarker: "keep-me", folders: [], notes: [] }, null, 2), "utf8");
  writeFileSync(lockFile, JSON.stringify({ pid: 999_999_999, ts: Date.now() - 60_000, token: "dead_token" }), "utf8");

  /**
   * @param {string[]} args
   * @returns {Promise<Record<string, unknown>>}
   */
  const spawnCli = (args) =>
    new Promise((resolve, reject) => {
      const child = spawn(process.execPath, ["--disable-warning=ExperimentalWarning", mcpServerPath, ...args], {
        env: { ...process.env, ...env },
        stdio: ["ignore", "pipe", "pipe"],
      });
      let out = "";
      let err = "";
      child.stdout.on("data", (c) => { out += String(c); });
      child.stderr.on("data", (c) => { err += String(c); });
      child.on("close", (code) => {
        if (code === 0) resolve(parseJsonObj(out.trim()));
        else reject(new Error(`CLI failed (${code}): ${err}`));
      });
    });

  const mcp = spawnMcpStdio(env, t);
  await mcp.rpc("initialize", { protocolVersion: "2024-11-05" });

  const [c1, c2, m1] = await Promise.all([
    spawnCli(["--cli", "create", "--title", "Contender Alpha"]),
    spawnCli(["create", "--title", "Contender Beta"]),
    mcp.rpc("tools/call", { name: "create_note", arguments: { title: "Contender Gamma" } }),
  ]);

  assert.equal(c1.ok, true);
  assert.equal(c2.ok, true);
  assert.equal(Boolean(mcpResult(m1).isError), false);

  const persisted = parseJsonObj(readFileSync(stateFile, "utf8"));
  assert.equal(persisted.schemaMarker, "keep-me");
  const titles = new Set(asArr(persisted.notes).map((n) => asObj(n).title));
  assert.equal(titles.has("Contender Alpha"), true);
  assert.equal(titles.has("Contender Beta"), true);
  assert.equal(titles.has("Contender Gamma"), true);
  assert.deepEqual(readdirSync(dir).filter((f) => f.startsWith(".notes-state.lock")), []);
});

void test("widget CRUD, CAS expectedPropsJson, corrupt history/state protection, and dual CLI commands work", async (t) => {
  const { dir, stateFile, env } = createIsolatedEnv(t);
  const initialProps = { title: "Storyboard", shots: [{ id: "01" }] };
  writeFileSync(
    stateFile,
    JSON.stringify({
      folders: [],
      notes: [
        {
          id: "note_w",
          title: "Widget Note",
          updatedAt: 100,
          blocks: [
            {
              id: "blk_w",
              type: "widget",
              props: { componentId: "bug-ledger", propsJson: JSON.stringify(initialProps), heightPx: 0 },
              children: [],
            },
          ],
        },
      ],
    }),
  );

  const mcp = spawnMcpStdio(env, t);
  await mcp.rpc("initialize", { protocolVersion: "2024-11-05" });

  // Update starter component with code only preserves manifest metadata + creates rollback snapshot
  const updatedComp = parseJsonObj(mcpFirstText(await mcp.rpc("tools/call", {
    name: "save_component",
    arguments: { id: "bug-ledger", code: "<div>custom v2</div>" },
  })));
  assert.equal(updatedComp.action, "updated");
  assert.equal(asObj(updatedComp.manifest).defaultHeight, 460);

  // Reserved and invalid component IDs are rejected
  assert.equal(mcpResult(await mcp.rpc("tools/call", {
    name: "save_component",
    arguments: { id: "chat-embed", name: "Hijack", code: "<div/>" },
  })).isError, true);
  assert.equal(mcpResult(await mcp.rpc("tools/call", {
    name: "save_component",
    arguments: { id: "Bad Upper!", name: "Bad", code: "<div/>" },
  })).isError, true);

  // Conditional widget update + stale CAS rejection
  const okUpdate = await mcp.rpc("tools/call", {
    name: "update_widget_in_note",
    arguments: { noteId: "note_w", blockId: "blk_w", expectedPropsJson: JSON.stringify(initialProps), propsPatch: { bpm: 120 } },
  });
  assert.equal(Boolean(mcpResult(okUpdate).isError), false);
  const staleUpdate = await mcp.rpc("tools/call", {
    name: "update_widget_in_note",
    arguments: { noteId: "note_w", blockId: "blk_w", expectedPropsJson: JSON.stringify(initialProps), propsPatch: { bpm: 999 } },
  });
  assert.equal(mcpResult(staleUpdate).isError, true);
  assert.match(mcpFirstText(staleUpdate), /WIDGET_PROPS_CHANGED/);

  // Direct CLI commands (ls, add, components, read) work without --cli prefix
  const cliEnv = { ...process.env, ...env };
  assert.ok(execFileSync(process.execPath, [mcpServerPath, "ls"], { env: cliEnv, encoding: "utf8" }).includes("note_w"));
  assert.ok(execFileSync(process.execPath, [mcpServerPath, "components", "--json"], { env: cliEnv, encoding: "utf8" }).includes("bug-ledger"));
  const added = parseJsonObj(execFileSync(process.execPath, [mcpServerPath, "add", "--note", "note_w", "Direct CLI note"], { env: cliEnv, encoding: "utf8" }));
  assert.equal(added.ok, true);

  // Corrupt history JSON causes notes_history to error, while writes still succeed without overwriting corrupt history
  const histPath = join(dir, "notes-history", "note_w.json");
  const brokenHist = "{corrupt-history";
  writeFileSync(histPath, brokenHist);
  assert.equal(mcpResult(await mcp.rpc("tools/call", { name: "notes_history", arguments: { noteId: "note_w" } })).isError, true);
  assert.equal(Boolean(mcpResult(await mcp.rpc("tools/call", { name: "append_note_markdown", arguments: { noteId: "note_w", text: "Safe write" } })).isError), false);
  assert.equal(readFileSync(histPath, "utf8"), brokenHist);

  // Corrupt state JSON refuses to write and NEVER overwrites disk bytes
  const corruptState = "{corrupt-state-bytes";
  writeFileSync(stateFile, corruptState);
  const failedCreate = await mcp.rpc("tools/call", { name: "create_note", arguments: { title: "Must not wipe" } });
  assert.equal(mcpResult(failedCreate).isError, true);
  assert.match(mcpFirstText(failedCreate), /Failed to parse notes state JSON/);
  assert.equal(readFileSync(stateFile, "utf8"), corruptState);
});
