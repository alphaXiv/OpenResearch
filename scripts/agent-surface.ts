#!/usr/bin/env node
// Writes an HTML explorer of everything orx gives agents: MCP tools, the CLI,
// prompts and skills. `node scripts/agent-surface.ts [out.html]`.

import { execFileSync, spawn } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const target = process.env.CARGO_TARGET_DIR ? resolve(process.env.CARGO_TARGET_DIR) : join(root, "target");
const out = resolve(process.argv[2] ?? join(target, "agent-surface.html"));
const dump = join(target, "agent-surface.json");

type Listing = { tools: unknown } | { error: string };

const isObject = (value: unknown): value is Record<string, unknown> => typeof value === "object" && value !== null;

function parseObject(text: string) {
  const value: unknown = JSON.parse(text);
  if (!isObject(value)) throw new Error("Expected a JSON object");
  return value;
}

function cargo(args: string[]) {
  execFileSync("cargo", args, { cwd: root, stdio: "inherit" });
}

/** Lists alphaXiv's tools through `orx alphaxiv-mcp`, filtered by this computer's sign-in as agents see them. */
function listAlphaxiv(orx: string) {
  return new Promise<Listing>((done) => {
    const child = spawn(orx, ["alphaxiv-mcp"], { stdio: ["pipe", "pipe", "pipe"] });
    let stdout = "";
    let stderr = "";
    const finish = (result: Listing) => {
      clearTimeout(timer);
      child.kill();
      done(result);
    };
    const timer = setTimeout(() => finish({ error: `orx alphaxiv-mcp did not list its tools in 20 s. ${stderr}`.trim() }), 20_000);
    child.on("error", (error) => finish({ error: `Could not start ${orx}: ${error.message}` }));
    child.stderr.on("data", (chunk: Buffer) => (stderr += chunk.toString()));
    child.stdout.on("data", (chunk: Buffer) => {
      stdout += chunk.toString();
      const lines = stdout.split("\n");
      stdout = lines.pop() ?? "";
      const reply = lines.map(parseObject).find((message) => message.id === 1);
      if (!reply) return;
      const { error, result } = reply;
      if (isObject(error)) finish({ error: String(error.message) });
      else if (isObject(result)) finish({ tools: result.tools });
      else finish({ error: "orx alphaxiv-mcp answered tools/list without a result" });
    });
    child.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/list", params: {} })}\n`);
  });
}

function revision() {
  const attempts: [string, string[]][] = [
    ["jj", ["log", "-r", "@", "--no-graph", "-T", 'change_id.shortest(8) ++ " " ++ description.first_line()']],
    ["git", ["log", "-1", "--format=%h %s"]],
  ];
  for (const [command, args] of attempts) {
    try {
      return execFileSync(command, args, { cwd: root, encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] }).trim();
    } catch {}
  }
  return null;
}

mkdirSync(target, { recursive: true });
cargo(["build", "--locked", "--bin", "orx"]);
const orx = join(target, "debug", process.platform === "win32" ? "orx.exe" : "orx");
execFileSync(orx, ["agent-surface", dump], { cwd: root, stdio: "inherit" });

const surface = parseObject(readFileSync(dump, "utf8"));
if (!isObject(surface.mcp)) throw new Error("orx agent-surface wrote no MCP tools");
surface.mcp.alphaxivListing = await listAlphaxiv(orx);
surface.generatedAt = new Date().toISOString();
surface.revision = revision();

const page = readFileSync(join(root, "scripts", "agent-surface.html"), "utf8").replace(
  "<!--SURFACE-->",
  () => `<script type="application/json" id="surface">${JSON.stringify(surface).replaceAll("<", "\\u003c")}</script>`,
);
writeFileSync(out, page);
console.info(out);
