/**
 * OpenResearch Notes Plugin-Modular MCP + CLI Server (zero external deps).
 * Composes incremental plugin packs into a table-driven JSON-RPC 2.0 stdio
 * server and dual-mode ergonomic CLI (`--cli <cmd>` or direct `<cmd>`).
 */
import {
  backlinksData, coreNotePluginMcp, deleteOrRestoreNote, getNoteData, historyData, listNotesData,
  mutateSingleBlock, outlineNoteData, searchNotesData, tasksData,
} from "./mcp/coreTools.ts";
import {
  COMPONENTS_DIR, CORE_NATIVE_MANIFESTS, isPlainObject, NATIVE_COMPONENT_LINKS, parseJsonUnknown,
  parseNoteRef, toText, WIDGET_API_GUIDE, type McpPluginPack, type McpToolDef, type ToolArgs, type ToolResult,
} from "./mcp/shared.ts";
import {
  extensionPluginMcp, installPluginData, listPluginsData, removePluginData, setPluginEnabledData,
} from "./mcp/pluginTools.ts";
import {
  collectBugLedgerIssues, getDiskComponent, listDiskComponents, paperAndClipPluginMcp,
  patchBugLedgerIssue, slidevPluginMcp, taskLedgerPluginMcp, widgetPluginMcp,
} from "./mcp/widgetPluginTools.ts";

export const MCP_PLUGINS: readonly McpPluginPack[] = [
  coreNotePluginMcp, extensionPluginMcp, widgetPluginMcp, taskLedgerPluginMcp, paperAndClipPluginMcp, slidevPluginMcp,
];
const TOOL_MAP = new Map<string, McpToolDef>();
export const TOOLS = MCP_PLUGINS.flatMap((pack) =>
  pack.tools.map((tool) => {
    TOOL_MAP.set(tool.name, tool);
    for (const alias of tool.aliases ?? []) TOOL_MAP.set(alias, tool);
    return { name: tool.name, description: tool.description, inputSchema: tool.inputSchema };
  }),
);
export function runTool(name: string, args: ToolArgs = {}): ToolResult | Promise<ToolResult> {
  const tool = TOOL_MAP.get(name);
  if (!tool) throw new Error(`Unknown tool: ${name}`);
  return tool.run(args);
}

// JSON-RPC 2.0 stdio transport (newline + Content-Length dual framing)
let useContentLengthFraming = false;
const MAX_MCP_STDIO_BYTES = 64 * 1024 * 1024;
let stdioBuf = Buffer.alloc(0);

function sendMessage(payload: Record<string, unknown>): void {
  const json = JSON.stringify(payload);
  process.stdout.write(useContentLengthFraming ? `Content-Length: ${Buffer.byteLength(json, "utf8")}\r\n\r\n${json}` : `${json}\n`);
}
function readResource(uri: string): { mimeType: string; text: string } | null {
  if (uri === "orx-notes://components") return { mimeType: "application/json", text: JSON.stringify({ componentsDir: COMPONENTS_DIR, components: listDiskComponents().map((c) => c.manifest) }, null, 2) };
  if (uri === "orx-notes://widget-api-guide") return { mimeType: "text/markdown", text: WIDGET_API_GUIDE };
  const m = /^orx-notes:\/\/components\/(native|widget)\/([a-z0-9][a-z0-9_-]{1,48})$/.exec(uri);
  if (!m) return null;
  const [, kind, compId] = m;
  const nativeInfo = Object.hasOwn(NATIVE_COMPONENT_LINKS, compId) ? NATIVE_COMPONENT_LINKS[compId] : undefined;
  const payload = kind === "widget" ? (() => { const e = getDiskComponent(compId); return e ? { kind, ...e } : null; })() : nativeInfo ? { kind, id: compId, ...nativeInfo } : null;
  return payload ? { mimeType: "application/json", text: JSON.stringify(payload, null, 2) } : null;
}
function handleRequest(msg: unknown): void {
  if (!isPlainObject(msg)) return;
  const rawId = msg.id;
  const id: string | number | null | undefined = typeof rawId === "string" || typeof rawId === "number" || rawId === null ? rawId : undefined;
  const method = typeof msg.method === "string" ? msg.method : undefined;
  const params = isPlainObject(msg.params) ? msg.params : undefined;
  const reply = (body: Record<string, unknown>) => { if (id !== undefined && id !== null) sendMessage({ jsonrpc: "2.0", id, ...body }); };
  try {
    if (method === "initialize") reply({ result: { protocolVersion: typeof params?.protocolVersion === "string" && params.protocolVersion ? params.protocolVersion : "2024-11-05", capabilities: { tools: {}, resources: {} }, serverInfo: { name: "openresearch-notes", version: "1.0.0" } } });
    else if (method === "notifications/initialized" || method === "notifications/cancelled") return;
    else if (method === "ping") reply({ result: {} });
    else if (method === "tools/list") reply({ result: { tools: TOOLS } });
    else if (method === "tools/call") {
      void Promise.resolve().then(() => runTool(typeof params?.name === "string" ? params.name : "", isPlainObject(params?.arguments) ? params.arguments : {})).then(
        (res) => reply({ result: { content: [{ type: "text", text: JSON.stringify(res, null, 2) }] } }),
        (err: unknown) => reply({ result: { isError: true, content: [{ type: "text", text: err instanceof Error ? err.message : String(err) }] } }),
      );
    } else if (method === "resources/list") {
      reply({ result: { resources: [
        { uri: "orx-notes://components", name: "Notes Component Registry", description: "Registered note components on disk", mimeType: "application/json" },
        { uri: "orx-notes://widget-api-guide", name: "Notes Widget Authoring Guide", description: "CSS vars and window.orxWidget guide", mimeType: "text/markdown" },
        ...Object.entries(NATIVE_COMPONENT_LINKS).map(([k, i]) => ({ uri: `orx-notes://components/native/${k}`, name: i.name, description: `Built-in ${i.blockType}`, mimeType: "application/json" })),
        ...listDiskComponents().map((c) => ({ uri: `orx-notes://components/widget/${c.manifest.id}`, name: c.manifest.name, description: c.manifest.description || "Custom component", mimeType: "application/json" })),
      ] } });
    } else if (method === "resources/read") {
      const uri = typeof params?.uri === "string" ? params.uri : "";
      const content = readResource(uri);
      reply(content ? { result: { contents: [{ uri, ...content }] } } : { error: { code: -32602, message: `Unknown resource URI: ${uri}` } });
    } else reply({ error: { code: -32601, message: `Method not found: ${method ?? ""}` } });
  } catch (err) { reply({ error: { code: -32603, message: err instanceof Error ? err.message : String(err) } }); }
}
function drainStdioBuffer(): void {
  while (stdioBuf.length > 0) {
    let start = 0;
    while (start < stdioBuf.length && (stdioBuf[start] === 0x0a || stdioBuf[start] === 0x0d || stdioBuf[start] === 0x20 || stdioBuf[start] === 0x09)) start += 1;
    if (start > 0) stdioBuf = stdioBuf.subarray(start);
    if (!stdioBuf.length) return;
    let raw: string | null = null;
    if (/^content-length:/i.test(stdioBuf.subarray(0, 16).toString("ascii"))) {
      useContentLengthFraming = true;
      const sep = stdioBuf.indexOf("\r\n\r\n");
      if (sep === -1) return;
      const m = /Content-Length:\s*(\d+)/i.exec(stdioBuf.subarray(0, sep).toString("ascii"));
      if (!m) { stdioBuf = stdioBuf.subarray(sep + 4); continue; }
      const len = Number(m[1]);
      if (!Number.isFinite(len) || len < 0 || len > MAX_MCP_STDIO_BYTES) { stdioBuf = Buffer.alloc(0); return; }
      if (stdioBuf.length < sep + 4 + len) return;
      raw = stdioBuf.subarray(sep + 4, sep + 4 + len).toString("utf8");
      stdioBuf = stdioBuf.subarray(sep + 4 + len);
    } else {
      const nl = stdioBuf.indexOf(0x0a);
      if (nl === -1) return;
      raw = stdioBuf.subarray(0, nl).toString("utf8").trim();
      stdioBuf = stdioBuf.subarray(nl + 1);
    }
    if (raw) { try { handleRequest(parseJsonUnknown(raw)); } catch (err) { process.stderr.write(`[orx-notes-mcp] parse error: ${err instanceof Error ? err.message : String(err)}\n`); } }
  }
}

// Table-driven dual CLI (`--cli <cmd>` OR direct `<known-cmd>`)
const CLI_HELP = `orx-note — OpenResearch Notes Plugin-Modular CLI & MCP Server
Usage: orx-note [--cli] <cmd> [args...] (no args -> JSON-RPC stdio MCP)
  ls|list | read <ref> | outline <id> | search <query> | add|append <text> | todo|tasks
  create --title <t> | edit <ref> | patch <ref> | move <ref> --target <id>
  rm|delete <id> [--forever] | restore <id> | trash | backlinks <id> | health | history <id>
  bug (ls|show|patch|attach) | components [ls|get <id>] | plugin (ls|install <file|id>|enable <id>|disable <id>|remove <id>)`;

const BOOL_FLAGS = new Set(["raw", "pruned", "json", "open", "bullet", "prepend", "delete", "no-ids", "all", "check", "uncheck", "forever", "create", "callout", "no-semantic"]);
const outLine = (s: string): void => { process.stdout.write(`${s}\n`); };
const outJson = (v: unknown, pretty = true): void => outLine(pretty ? JSON.stringify(v, null, 2) : JSON.stringify(v));

interface CliCtx { pos: string[]; b: (k: string) => boolean; s: (k: string) => string | undefined; multi: { debug: string[]; addTag: string[]; removeTag: string[] }; }

const CLI_HANDLERS: Record<string, (c: CliCtx) => void | Promise<void>> = {
  ls: ({ b }) => { const res = listNotesData(); if (b("json")) outJson(res); else for (const n of res.notes) outLine(`${n.id}  [${n.blockCount} blk]  ${n.title}`); },
  read: ({ pos, b, s }) => {
    const format = b("raw") ? "raw" : b("pruned") ? "pruned" : "compact";
    const res = getNoteData({ noteId: pos[1] || "", format, includeIds: !b("no-ids") });
    if (b("json") || format !== "compact") { outJson(res); return; }
    const maxChars = s("max-chars") ? Number(s("max-chars")) : 6000;
    const outline = maxChars > 0 && (res.outline?.length ?? 0) > maxChars ? `${(res.outline ?? "").slice(0, maxChars)}\n… (truncated at ${maxChars} chars)` : (res.outline ?? "");
    outLine(`# ${res.title} (${res.blockId ? `${res.id}#${res.blockId}` : res.id})\n${outline}`);
  },
  outline: ({ pos, b, s }) => {
    const res = outlineNoteData({ noteId: pos[1], maxDepth: s("depth") ? Number(s("depth")) : 3 });
    if (b("json")) { outJson(res); return; }
    outLine(`# Outline: ${res.title} (${res.noteId}) [${res.sectionCount} sections]`);
    for (const sec of res.sections) outLine(`${"  ".repeat(sec.depth)}[${sec.type}#${sec.blockId}] ${sec.preview}${sec.childCount ? ` (+${sec.childCount})` : ""}`);
  },
  search: ({ pos, b, s }) => {
    const query = pos.slice(1).join(" ").trim();
    if (!query) throw new Error("Missing search query");
    const res = searchNotesData({ query, limit: s("limit") ? Number(s("limit")) : 25 });
    if (b("json")) outJson(res); else if (!res.hits.length) outLine("No matches."); else for (const h of res.hits) outLine(`${h.ref}  [${h.title}]  ${h.snippet || ""}`);
  },
  add: async ({ pos, b, s }) => outJson(await runTool("append_blocks", { noteId: s("note"), text: s("text") || pos.slice(1).join(" ").trim(), callout: b("callout"), icon: s("icon") }), false),
  todo: ({ b, s }) => {
    const res = tasksData({ onlyOpen: b("open"), noteId: s("note") });
    if (b("json")) outJson(res); else if (!res.tasks.length) outLine("No tasks."); else for (const t of res.tasks) outLine(`[${t.checked ? "x" : " "}] orx-note://${t.noteId}#${t.blockId} [${t.noteTitle}] ${t.text}`);
  },
  create: async ({ pos, s }) => outJson(await runTool("create_note", { title: s("title") || pos.slice(1).join(" "), text: s("text") || "", folderId: s("folder") }), false),
  patch: async ({ pos, b, s }) => outJson(await runTool("update_block", { noteId: pos[1] || "", oldText: s("replace"), newText: s("with") ?? "", replaceAll: b("all"), ...(b("check") ? { checked: true } : b("uncheck") ? { checked: false } : {}) }), false),
  move: async ({ pos, s }) => outJson(await runTool("notes_move_section", { noteId: pos[1] || "", targetBlockId: s("target") || "", placement: s("placement") || "after" }), false),
  edit: async ({ pos, b, s }) => {
    const ref = pos[1] || "";
    const under = s("under");
    outJson(under
      ? await runTool("notes_append_under_heading", { noteId: parseNoteRef(ref).noteId || undefined, heading: under, text: s("text") || s("append") || "", bullet: b("bullet"), prepend: b("prepend") })
      : mutateSingleBlock({ noteId: ref, text: s("text"), append: s("append"), remove: b("delete"), bullet: b("bullet"), toolName: "cli_edit_block" }), false);
  },
  rm: ({ pos, b }) => outJson(deleteOrRestoreNote(pos[1] || "", b("forever") ? "forever" : "trash"), false),
  restore: ({ pos }) => outJson(deleteOrRestoreNote(pos[1] || "", "restore"), false),
  trash: ({ b }) => {
    const trashed = listNotesData({ includeDeleted: true }).notes.filter((n) => Boolean(n.deletedAt));
    if (b("json")) outJson({ count: trashed.length, notes: trashed }); else if (!trashed.length) outLine("Trash is empty."); else for (const n of trashed) outLine(`${n.id}  [trashed]  ${n.title}`);
  },
  backlinks: ({ pos, b }) => {
    const res = backlinksData({ noteId: parseNoteRef(pos[1] || "").noteId || undefined });
    if (b("json")) { outJson(res); return; }
    outLine(`# Backlinks: ${res.title} (${res.noteId})\nbacklinks (${res.backlinks.length}):`);
    for (const bl of res.backlinks) outLine(`  <- orx-note://${bl.sourceNoteId}#${bl.sourceBlockId} [${bl.sourceTitle}] ${bl.context}`);
  },
  health: async () => outJson(await runTool("notes_graph_health", {})),
  history: ({ pos, b, s }) => {
    const diff = s("diff");
    const res = historyData({ noteId: parseNoteRef(pos[1] || "").noteId || undefined, diffWithVersionId: diff, limit: s("limit") ? Number(s("limit")) : 10 });
    if (b("json") || diff) outJson(res); else for (const v of res.versions) outLine(`${v.id}  ${new Date(v.ts).toISOString()}  [${v.source}]  ${v.blockCount}blk  ${v.label || v.title}`);
  },
  components: async ({ pos, b }) => {
    if (pos[1] === "get") { outJson(await runTool("get_component", { id: pos[2] || "" })); return; }
    const components = [...CORE_NATIVE_MANIFESTS, ...listDiskComponents().map((c) => c.manifest)];
    if (b("json")) outJson({ componentsDir: COMPONENTS_DIR, count: components.length, components });
    else for (const c of components) outLine(`${c.id}  [/${c.slashCommand || c.id}]  ${c.name || c.id}`);
  },
  plugin: ({ pos, b }) => {
    const sub = pos[1] || "ls";
    if (sub === "ls" || sub === "list") {
      const res = listPluginsData();
      if (b("json")) { outJson(res); return; }
      const builtins = Array.isArray(res.builtins) ? res.builtins : [];
      const installed = Array.isArray(res.installed) ? res.installed : [];
      for (const item of builtins) {
        if (isPlainObject(item)) outLine(`${toText(item.id)}  [core/builtin]  ${toText(item.name)}`);
      }
      for (const item of installed) {
        if (isPlainObject(item) && isPlainObject(item.manifest)) {
          const mid = toText(item.manifest.id);
          const mver = toText(item.manifest.version) || "1.0.0";
          const mname = toText(item.manifest.name) || mid;
          outLine(`${mid}  [${item.enabled ? "enabled" : "disabled"} v${mver}]  ${mname}`);
        }
      }
    } else if (sub === "install") {
      outJson(installPluginData(pos[2] || ""));
    } else if (sub === "enable") {
      outJson(setPluginEnabledData(pos[2] || "", true));
    } else if (sub === "disable") {
      outJson(setPluginEnabledData(pos[2] || "", false));
    } else if (sub === "remove" || sub === "rm" || sub === "uninstall") {
      outJson(removePluginData(pos[2] || ""));
    } else {
      throw new Error(`Unknown plugin subcommand: ${sub} (expected ls|install|enable|disable|remove)`);
    }
  },
  bug: ({ pos, b, s, multi }) => {
    const sub = pos[1] || "ls";
    const noteId = s("note");
    const blockId = s("block");
    if (sub === "ls" || sub === "list") {
      let rows = collectBugLedgerIssues(noteId, blockId);
      if (b("open")) rows = rows.filter((r) => r.issue.status !== "已修复" && r.issue.status !== "已归档");
      if (s("status")) rows = rows.filter((r) => (r.issue.status || "待处理") === s("status"));
      if (s("priority")) rows = rows.filter((r) => r.issue.priority === s("priority"));
      if (b("json")) outJson({ count: rows.length, issues: rows });
      else for (const r of rows) outLine(`${r.issue.id}  [${r.issue.status || "待处理"}/${r.issue.priority || "normal"}]  ${r.issue.title || ""}  (${r.noteId}#${r.blockId})`);
    } else if (sub === "show") {
      const found = collectBugLedgerIssues(noteId, blockId).find((r) => r.issue.id === (pos[2] || ""));
      if (!found) throw new Error(`Bug issue not found: ${pos[2] || ""}`);
      outJson(found);
    } else if (sub === "patch") {
      const issueId = pos[2] || "";
      if (!issueId) throw new Error("Missing issueId: orx-note bug patch <issueId> ...");
      const debugPatch = Object.fromEntries(multi.debug.map((p) => { const eq = p.indexOf("="); return eq > 0 ? [p.slice(0, eq).trim(), p.slice(eq + 1).trim()] : null; }).filter((x): x is [string, string] => x !== null));
      const parentFlag = s("parent");
      const tagsFlag = s("tags");
      outJson(patchBugLedgerIssue({
        noteId, blockId, issueId, create: b("create"),
        ...(s("title") !== undefined ? { title: s("title") } : {}), ...(s("status") !== undefined ? { status: s("status") } : {}),
        ...(s("priority") !== undefined ? { priority: s("priority") } : {}), ...(parentFlag !== undefined ? { parentId: parentFlag === "null" ? null : parentFlag } : {}),
        ...(s("report") !== undefined ? { report: s("report") } : {}), ...(tagsFlag !== undefined ? { tags: tagsFlag.split(",").map((t) => t.trim()).filter(Boolean) } : {}),
        ...(multi.addTag.length ? { addTags: multi.addTag } : {}), ...(multi.removeTag.length ? { removeTags: multi.removeTag } : {}),
        ...(Object.keys(debugPatch).length ? { debugPatch } : {}), ...(s("note-text") !== undefined ? { appendBodyText: s("note-text") } : {}),
      }));
    } else if (sub === "attach") {
      const issueId = pos[2] || "";
      const src = s("src") || "";
      if (!issueId || !src) throw new Error("Usage: orx-note bug attach <issueId> --src <urlOrPath>");
      outJson(patchBugLedgerIssue({ noteId, blockId, issueId, attachEvidence: [{ src, ...(s("caption") ? { caption: s("caption") } : {}) }] }));
    } else throw new Error(`Unknown bug subcommand: ${sub} (expected ls|show|patch|attach)`);
  },
};
const CLI_ALIASES: Record<string, string> = { list: "ls", append: "add", tasks: "todo", delete: "rm", plugins: "plugin" };
const KNOWN_CLI_COMMANDS = new Set([...Object.keys(CLI_HANDLERS), ...Object.keys(CLI_ALIASES), "help", "-h", "--help"]);

async function runCli(argv: readonly string[]): Promise<number> {
  const flags: Record<string, string | boolean | undefined> = {};
  const multi = { debug: [] as string[], addTag: [] as string[], removeTag: [] as string[] };
  const pos: string[] = [];
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (a === "-h" || a === "--help") { flags.help = true; continue; }
    if (a.startsWith("--")) {
      const k = a.slice(2);
      if (BOOL_FLAGS.has(k)) { flags[k] = true; continue; }
      if (i + 1 < argv.length) {
        const v = argv[++i];
        if (k === "debug") multi.debug.push(v);
        else if (k === "add-tag") multi.addTag.push(v); else if (k === "remove-tag") multi.removeTag.push(v);
        else flags[k] = v;
      }
    } else pos.push(a);
  }
  const cmd = pos[0];
  if (!cmd || cmd === "help" || flags.help) { outLine(CLI_HELP); return 0; }
  const key = CLI_ALIASES[cmd] ?? cmd;
  const handler = Object.hasOwn(CLI_HANDLERS, key) ? CLI_HANDLERS[key] : undefined;
  try {
    if (!handler) throw new Error(`Unknown command: ${cmd} (run --help)`);
    await handler({ pos, b: (k) => Boolean(flags[k]), s: (k) => (typeof flags[k] === "string" ? flags[k] : undefined), multi });
    return 0;
  } catch (err) {
    process.stderr.write(`Error: ${err instanceof Error ? err.message : String(err)}\n`);
    return 1;
  }
}

const firstArg = process.argv[2];
if (firstArg === "--cli") {
  void runCli(process.argv.slice(3)).then((code) => process.exit(code));
} else if (firstArg && KNOWN_CLI_COMMANDS.has(firstArg)) {
  void runCli(process.argv.slice(2)).then((code) => process.exit(code));
} else {
  process.stdin.on("data", (chunk: Buffer | string) => {
    const chunkBuf = typeof chunk === "string" ? Buffer.from(chunk, "utf8") : chunk;
    if (stdioBuf.length + chunkBuf.length > MAX_MCP_STDIO_BYTES) { stdioBuf = Buffer.alloc(0); return; }
    stdioBuf = Buffer.concat([stdioBuf, chunkBuf]);
    drainStdioBuffer();
  });
  process.stdin.on("end", () => {
    const rest = stdioBuf.toString("utf8").trim();
    if (rest.startsWith("{")) { try { handleRequest(parseJsonUnknown(rest)); } catch { /* partial */ } }
    stdioBuf = Buffer.alloc(0);
  });
}
