import { readFileSync, writeFileSync } from "node:fs";

const schemaFile = new URL("../src/api.schema.json", import.meta.url);
const outFile = new URL("../src/api.gen.ts", import.meta.url);
const check = process.argv.includes("--check");

const schema = JSON.parse(readFileSync(schemaFile, "utf8"));
const defs = schema.$defs ?? {};

const typeName = (name) =>
  name
    .split(/[^A-Za-z0-9]+/)
    .filter(Boolean)
    .map((word) => word[0].toUpperCase() + word.slice(1))
    .join("");
const prop = (name) => (/^[A-Za-z_$][\w$]*$/.test(name) ? name : JSON.stringify(name));
function group(type) {
  let top = type;
  while (/\{[^{}]*\}|\([^()]*\)|\[[^[\]]*\]/.test(top)) top = top.replace(/\{[^{}]*\}|\([^()]*\)|\[[^[\]]*\]/g, "");
  return /[|&]/.test(top) ? `(${type})` : type;
}

function union(types) {
  const unique = [...new Set(types)];
  return unique.includes("unknown") ? "unknown" : unique.join(" | ");
}

function resolve(schema) {
  return schema?.$ref ? defs[schema.$ref.split("/").pop()] : schema;
}

function ts(schema) {
  if (schema === undefined || schema === true) return "unknown";
  if (schema === false) return "never";
  if (schema.$ref) {
    const name = schema.$ref.split("/").pop();
    if (!(name in defs)) throw new Error(`api-gen: ${schema.$ref} has no definition`);
    return typeName(name);
  }
  if ("const" in schema) return JSON.stringify(schema.const);
  if (schema.enum) return union(schema.enum.map((value) => JSON.stringify(value)));
  const alternatives = schema.anyOf ?? schema.oneOf;
  if (alternatives) {
    const shared = { ...schema, anyOf: undefined, oneOf: undefined };
    const base = Object.keys(shared).some((key) => key === "type" || key === "properties") ? [ts(shared)] : [];
    return union(alternatives.map((alternative) => [...base, group(ts(alternative))].join(" & ")));
  }
  if (schema.allOf) return schema.allOf.map((part) => group(ts(part))).join(" & ");
  if (Array.isArray(schema.type)) return union(schema.type.map((type) => ts({ ...schema, type })));
  switch (schema.type) {
    case "null":
      return "null";
    case "boolean":
      return "boolean";
    case "integer":
    case "number":
      return "number";
    case "string":
      return "string";
    case "array":
      return schema.prefixItems
        ? `[${schema.prefixItems.map(ts).join(", ")}]`
        : `${group(ts(schema.items))}[]`;
    case "object":
      return object(schema);
    default:
      return schema.properties ? object(schema) : "unknown";
  }
}

function object(schema) {
  const required = new Set(schema.required ?? []);
  const fields = Object.entries(schema.properties ?? {}).map(
    ([name, value]) => `${prop(name)}${required.has(name) ? "" : "?"}: ${ts(value)}`,
  );
  const extra = schema.additionalProperties;
  if (fields.length === 0) {
    if (extra && extra !== true) return `Record<string, ${ts(extra)}>`;
    return extra === false ? "Record<string, never>" : "Record<string, unknown>";
  }
  return `{ ${fields.join("; ")} }`;
}

function eventMap(events) {
  const variants = resolve(events)?.oneOf ?? resolve(events)?.anyOf ?? [];
  return variants.map((variant) => {
    const name = resolve(variant.properties?.event);
    const event = name?.const ?? name?.enum?.[0];
    if (typeof event !== "string") throw new Error("api-gen: an event variant has no name");
    return `  ${JSON.stringify(event)}: ${ts(variant.properties.data)};`;
  });
}

const lines = [];
for (const [name, def] of Object.entries(defs)) lines.push(`export type ${typeName(name)} = ${ts(def)};`, "");

lines.push("export interface Commands {");
for (const command of schema.commands) {
  lines.push(
    `  ${JSON.stringify(command.name)}: {`,
    `    params: ${ts(command.params)};`,
    `    input: ${ts(command.input)};`,
    `    output: ${ts(command.output)};`,
    `    error: ${ts(command.error)};`,
    "  };",
  );
}
lines.push("}", "");

lines.push("export const commands = {");
for (const command of schema.commands.filter((command) => command.method)) {
  const query = command.query ? ", query: true" : "";
  lines.push(`  ${JSON.stringify(command.name)}: { method: ${JSON.stringify(command.method)}, path: ${JSON.stringify(command.path)}${query} },`);
}
lines.push("} as const;", "");

if (schema.events) lines.push("export interface UiEventMap {", ...eventMap(schema.events), "}", "");

const generated = `${lines.join("\n").trimEnd()}\n`;

if (check) {
  let current = "";
  try {
    current = readFileSync(outFile, "utf8");
  } catch {
    current = "";
  }
  if (current !== generated) {
    console.error("ui/src/api.gen.ts is stale: run `pnpm --dir ui api:gen` and commit the result.");
    process.exit(1);
  }
} else {
  writeFileSync(outFile, generated);
}
