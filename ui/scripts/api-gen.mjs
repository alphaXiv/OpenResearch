import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const uiDir = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const schemaPath = resolve(uiDir, "src/api.schema.json");
const outPath = resolve(uiDir, "src/api.gen.ts");
const schema = JSON.parse(readFileSync(schemaPath, "utf8"));

function committed() {
  try {
    const text = execFileSync("git", ["show", "HEAD:ui/src/api.schema.json"], {
      cwd: uiDir,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "ignore"],
    });
    return JSON.parse(text);
  } catch {
    return null;
  }
}

function shrinkage(before, after) {
  const problems = [];
  const commands = new Map(after.commands.map((command) => [command.name, command]));
  for (const old of before.commands) {
    const now = commands.get(old.name);
    if (!now) problems.push(`command ${old.name} was removed`);
    else if (now.method !== old.method || now.path !== old.path)
      problems.push(`command ${old.name} moved from ${old.method} ${old.path} to ${now.method} ${now.path}`);
  }
  for (const space of ["outputs", "inputs"]) {
    for (const [name, old] of Object.entries(before[space] ?? {})) {
      const now = after[space]?.[name];
      if (!now) {
        problems.push(`type ${name} was removed from ${space}`);
        continue;
      }
      const required = new Set(now.required ?? []);
      for (const field of Object.keys(old.properties ?? {}))
        if (!(field in (now.properties ?? {}))) problems.push(`field ${name}.${field} was removed`);
      if (space === "inputs")
        for (const field of required)
          if (!(old.required ?? []).includes(field)) problems.push(`input field ${name}.${field} became required`);
    }
  }
  return problems;
}

const before = committed();
const problems = before ? shrinkage(before, schema) : [];
if (problems.length) {
  console.error(`Fields only grow: older dashboards and agents still read them.\n${problems.map((p) => `  ${p}`).join("\n")}`);
  process.exit(1);
}

const names = { outputs: {}, inputs: {} };
const reserved = new Set(["Method", "Send", "Init", "commands"]);
for (const name of Object.keys(schema.outputs)) names.outputs[name] = name;
for (const [name, definition] of Object.entries(schema.inputs)) {
  const shared = JSON.stringify(definition).replaceAll('"#/inputs/', '"#/outputs/') === JSON.stringify(schema.outputs[name]);
  names.inputs[name] = !(name in schema.outputs) || shared ? name : `${name}Input`;
}
for (const name of [...Object.values(names.outputs), ...Object.values(names.inputs)])
  if (reserved.has(name)) throw new Error(`The Rust type ${name} clashes with a name api.gen.ts exports; rename it with #[schemars(rename = "...")].`);

const wrap = (type) => (/[|&]/.test(type) ? `(${type})` : type);
const union = (types) => [...new Set(types)].join(" | ");
const key = (name) => (/^[A-Za-z_$][\w$]*$/.test(name) ? name : JSON.stringify(name));
const ignored = new Set(["$schema", "title", "description", "format", "minimum", "maximum", "default", "examples"]);

function ts(s) {
  if (s === true || s === undefined || Object.keys(s).every((k) => ignored.has(k))) return "unknown";
  if (s === false) return "never";
  if (s.$ref) {
    const [, space, name] = s.$ref.match(/^#\/(\w+)\/(.+)$/);
    return names[space][name];
  }
  if ("const" in s) return JSON.stringify(s.const);
  if (s.enum) return union(s.enum.map((value) => JSON.stringify(value)));
  if (s.anyOf || s.oneOf) return union((s.anyOf ?? s.oneOf).map(ts));
  if (s.allOf) return s.allOf.map((part) => wrap(ts(part))).join(" & ");
  const types = Array.isArray(s.type) ? s.type : [s.type ?? "object"];
  return union(types.map((type) => one(type, s)));
}

function one(type, s) {
  if (type === "integer" || type === "number") return "number";
  if (type === "string" && /^\^[\w:.-]+$/.test(s.pattern ?? "")) return `\`${s.pattern.slice(1)}\${string}\``;
  if (type === "string" || type === "boolean" || type === "null") return type;
  if (type === "array") return s.prefixItems ? `[${s.prefixItems.map(ts).join(", ")}]` : `${wrap(ts(s.items))}[]`;
  const fields = fieldsOf(s);
  const rest = s["x-open"] ? " [key: string]: unknown;" : "";
  if (fields.length) return `{ ${fields.join(" ")}${rest} }`;
  if (s.additionalProperties !== undefined && s.additionalProperties !== false) return `Record<string, ${ts(s.additionalProperties)}>`;
  return "Record<string, never>";
}

let omitted = false;

function present(s) {
  if (!omitted || s["x-nullable"]) return s;
  if (Array.isArray(s.type) && s.type.includes("null")) return { ...s, type: s.type.filter((type) => type !== "null") };
  if (s.anyOf?.some((member) => member.type === "null")) return { ...s, anyOf: s.anyOf.filter((member) => member.type !== "null") };
  return s;
}

function fieldsOf(s) {
  const required = new Set(s.required ?? []);
  return Object.entries(s.properties ?? {}).map(([name, field]) =>
    required.has(name) ? `${key(name)}: ${ts(field)};` : `${key(name)}?: ${ts(present(field))};`);
}

function declare(name, s) {
  const plain = s.type === "object" && s.properties && !s.additionalProperties && !s["x-open"] && !s.anyOf && !s.oneOf && !s.allOf;
  if (plain) return `export interface ${name} {\n${fieldsOf(s).map((field) => `  ${field}`).join("\n")}\n}\n`;
  const members = s.anyOf ?? s.oneOf;
  if (members) return `export type ${name} =\n${[...new Set(members.map(ts))].map((member) => `  | ${member}`).join("\n")};\n`;
  return `export type ${name} = ${ts(s)};\n`;
}

const declarations = [];
for (const [name, definition] of Object.entries(schema.outputs)) {
  omitted = names.inputs[name] !== name;
  declarations.push(declare(name, definition));
  omitted = false;
}
for (const [name, definition] of Object.entries(schema.inputs))
  if (names.inputs[name] !== name || !(name in schema.outputs)) declarations.push(declare(names.inputs[name], definition));

const camel = (name) => name.replace(/[_-](\w)/g, (_, letter) => letter.toUpperCase());
const tree = {};
let usesQuery = false;
for (const command of schema.commands) {
  const params = command.params.map((param) => `${camel(param)}: string`);
  const path = command.path.replace(/\{(\w+)\}/g, (_, param) => `\${encodeURIComponent(${camel(param)})}`);
  let url = `\`${path}\``;
  let body = "undefined";
  if (command.input.in !== "none") {
    const type = ts(command.input.schema);
    const definition = command.input.schema.$ref ? schema.inputs[command.input.schema.$ref.split("/").pop()] : command.input.schema;
    const optional = command.input.in === "query" && !(definition.required ?? []).length;
    params.push(optional ? `input: ${type} = {}` : `input: ${type}`);
    if (command.input.in === "query") {
      usesQuery = true;
      url = `\`${path}\${query(input)}\``;
    } else body = "input";
  }
  params.push("init?: Init");
  const fn = `(${params.join(", ")}) => send<${ts(command.output)}>("${command.method}", ${url}, ${body}, init)`;
  const parts = command.name.split(".");
  let node = tree;
  for (const part of parts.slice(0, -1)) node = node[part] ??= {};
  node[parts.at(-1)] = fn;
}

const render = (node, indent) =>
  `{\n${Object.entries(node)
    .map(([name, value]) => `${indent}  ${key(name)}: ${typeof value === "string" ? value : render(value, `${indent}  `)},`)
    .join("\n")}\n${indent}}`;

const queryHelper = `function query(input: object) {
  const params = new URLSearchParams();
  for (const [name, value] of Object.entries(input))
    if (value !== undefined && value !== null) params.set(name, String(value));
  const text = params.toString();
  return text ? \`?\${text}\` : "";
}

`;

const out = `${declarations.join("\n")}
export type Method = "GET" | "POST" | "PUT" | "PATCH" | "DELETE";

export type Init = AbortSignal | { signal?: AbortSignal; keepalive?: boolean };

export type Send = <T>(method: Method, path: string, body: unknown, init?: Init) => Promise<T>;

${usesQuery ? queryHelper : ""}export function commands(send: Send) {
  return ${render(tree, "  ")};
}
`;
writeFileSync(outPath, out);
