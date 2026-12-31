import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { anything, array, boolean, either, number, object, optional, record, string, type Check, type Checked } from "../../e2e/src/shape.ts";

type Direction = "in" | "out";
type Schema = boolean | SchemaObject;
type Defs = Record<string, Schema>;
interface SchemaObject {
  $ref?: string;
  const?: unknown;
  enum?: unknown[];
  type?: string | string[];
  pattern?: string;
  properties?: Defs;
  required?: string[];
  additionalProperties?: Schema;
  items?: Schema;
  prefixItems?: Schema[];
  allOf?: Schema[];
  anyOf?: Schema[];
  oneOf?: Schema[];
}

const isSchema: Check<Schema> = (value) => typeof value === "boolean" || isSchemaObject(value);
const isSchemaObject: Check<SchemaObject> = object({
  $ref: optional(string),
  const: anything,
  enum: optional(array(anything)),
  type: optional(either(string, array(string))),
  pattern: optional(string),
  properties: optional(record(isSchema)),
  required: optional(array(string)),
  additionalProperties: optional(isSchema),
  items: optional(isSchema),
  prefixItems: optional(array(isSchema)),
  allOf: optional(array(isSchema)),
  anyOf: optional(array(isSchema)),
  oneOf: optional(array(isSchema)),
});
const isCommand = object({
  name: string,
  method: optional(string),
  path: optional(string),
  query: optional(boolean),
  params: optional(isSchema),
  input: optional(isSchema),
  output: optional(isSchema),
  error: optional(isSchema),
});
const shared = {
  protocol: optional(number),
  $defs: optional(record(isSchema)),
  commands: array(isCommand),
  events: optional(isSchema),
  errors: optional(isSchema),
  serverFrames: optional(isSchema),
  clientFrames: optional(isSchema),
};
const isShippedApi = object(shared);
const isApi = object({
  ...shared,
  restartRefused: string,
  apiPrefix: string,
  routes: array(object({ path: string, output: optional(isSchema) })),
});
type Command = Checked<typeof isCommand>;
type ShippedApi = Checked<typeof isShippedApi>;

const schemaFile = new URL("../src/api/api.schema.json", import.meta.url);
const outFile = new URL("../src/api/api.gen.ts", import.meta.url);
const check = process.argv.includes("--check");
const baselineRef = process.argv.find((arg) => arg.startsWith("--baseline="))?.slice("--baseline=".length) ?? "origin/main";

const deprecations: Partial<Record<string, string[]>> = {
  10: [
    "chat.milestone",
    "chats.report",
    "chats.report.markRead",
    "chats.report.models",
    "chats.report.refresh",
    "chats.report.setEnabled",
    "chats.report.setModel",
    "compute.backends",
    "remote.update",
    "settings.uiState.get output.statusForNewChats",
    "settings.uiState.set input.statusForNewChats",
    'events{event="chat.report"}',
  ],
};

function parseSchema<T>(check: Check<T>, text: string, file: string): T {
  const value: unknown = JSON.parse(text);
  if (!check(value)) throw new Error(`api-gen: ${file} is not a schema that orx schema writes`);
  return value;
}

const schema = parseSchema(isApi, readFileSync(schemaFile, "utf8"), "src/api/api.schema.json");
const defs = schema.$defs ?? {};

function git(...args: string[]) {
  return execFileSync("git", args, { cwd: new URL("..", import.meta.url), encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });
}

function baseline() {
  try {
    git("rev-parse", "--verify", "--quiet", `${baselineRef}^{commit}`);
  } catch {
    const message = `api-gen: can't find ${baselineRef} to compare against, so removed fields aren't checked. Run \`git fetch origin main\`.`;
    if (check) {
      console.error(message);
      process.exit(1);
    }
    console.warn(message);
    return undefined;
  }
  const shippedFile = git("ls-tree", "--name-only", "--full-name", baselineRef, "--", "src/api/api.schema.json", "src/api.schema.json").trim().split("\n")[0];
  if (!shippedFile) {
    console.warn(`api-gen: ${baselineRef} has no ui/src/api/api.schema.json, so there are no shipped fields to check.`);
    return undefined;
  }
  const shipped = parseSchema(isShippedApi, git("show", `${baselineRef}:${shippedFile}`), `${baselineRef}:${shippedFile}`);
  if (!shipped.commands.length) {
    throw new Error(`api-gen: ${baselineRef}:${shippedFile} must contain a nonempty commands array`);
  }
  return shipped;
}

const valuesOf = (node: SchemaObject) => ("const" in node ? [node.const] : node.enum);
const typesOf = (node: SchemaObject) => (node.type === undefined ? undefined : [node.type].flat());
const accepts = (types: string[], type: string) => types.includes(type) || (type === "integer" && types.includes("number"));
const inputLocation = (command: Command) => command.query || command.method === "GET" || command.method === "DELETE" ? "query string" : "request body";
const variantsOf = (node: SchemaObject) => node.oneOf ?? node.anyOf;
const refName = (node: Schema | undefined) => (typeof node === "object" ? node.$ref?.split("/").pop() : undefined);

function removals(shipped: ShippedApi) {
  const oldDefs = shipped.$defs ?? {};
  let seen = new Set<string>();
  const deref = (node: Schema | undefined, from: Defs): SchemaObject => {
    let current = node;
    for (let step = 0, name = refName(current); name && step < 32; step++, name = refName(current)) current = from[name];
    return typeof current === "object" ? current : {};
  };
  const tagOf = (variant: Schema) =>
    Object.entries(deref(variant, oldDefs).properties ?? {})
      .flatMap(([name, field]) => {
        const values = valuesOf(deref(field, oldDefs));
        return values?.length === 1 ? [{ name, value: values[0] }] : [];
      })
      .at(0);

  function compare(before: Schema, after: Schema, at: string, dir: Direction): string[] {
    const [oldName, newName] = [refName(before), refName(after)];
    if (oldName && newName) {
      const pair = `${dir}:${oldName}>${newName}`;
      if (seen.has(pair)) return [];
      seen.add(pair);
    }
    const was = deref(before, oldDefs);
    const now = deref(after, defs);
    const problems: string[] = [];
    const wasRequired = new Set(was.required ?? []);
    const nowRequired = new Set(now.required ?? []);
    for (const [name, field] of Object.entries(was.properties ?? {})) {
      const path = `${at}.${name}`;
      const next = now.properties?.[name];
      if (next === undefined) {
        problems.push(`${path} was removed`);
        continue;
      }
      if (!wasRequired.has(name) && nowRequired.has(name)) problems.push(`${path} became required`);
      if (dir === "out" && wasRequired.has(name) && !nowRequired.has(name)) problems.push(`${path} became optional`);
      problems.push(...compare(field, next, path, dir));
    }
    if (dir === "in") {
      for (const name of nowRequired) {
        if (!(name in (was.properties ?? {})) && !wasRequired.has(name)) problems.push(`${at}.${name} is new and required`);
      }
    }
    const beforeTypes = typesOf(was);
    const afterTypes = typesOf(now);
    if (beforeTypes && afterTypes) {
      const [from, to] = dir === "in" ? [beforeTypes, afterTypes] : [afterTypes, beforeTypes];
      if (!from.every((type) => accepts(to, type))) {
        problems.push(`${at} changed type from ${beforeTypes.join("|")} to ${afterTypes.join("|")}`);
      }
    }
    const beforeValues = valuesOf(was);
    const afterValues = valuesOf(now);
    const [sent, accepted] = dir === "in" ? [beforeValues, afterValues] : [afterValues, beforeValues];
    if (accepted && !sent) {
      problems.push(dir === "in" ? `${at} now accepts only a fixed set of values` : `${at} no longer limits the values it can return`);
    }
    if (accepted && sent) {
      for (const value of sent) {
        if (!accepted.some((other) => JSON.stringify(other) === JSON.stringify(value))) {
          problems.push(`${at} ${dir === "in" ? "no longer accepts" : "can now return"} ${JSON.stringify(value)}`);
        }
      }
    }
    for (const [part, suffix] of [["items", "[]"], ["additionalProperties", "{}"]] as const) {
      const wasPart = was[part];
      const nowPart = now[part];
      if (typeof wasPart === "object" && typeof nowPart === "object") problems.push(...compare(wasPart, nowPart, `${at}${suffix}`, dir));
    }
    (was.allOf ?? []).forEach((part, index) => {
      const next = now.allOf?.[index];
      if (next) problems.push(...compare(part, next, `${at}&${index}`, dir));
    });
    const pageIgnoresUnknown = at === "serverFrames";
    if (dir === "out" && !pageIgnoresUnknown) {
      const previous = variantsOf(was) ?? [was];
      for (const [index, variant] of (variantsOf(now) ?? []).entries()) {
        if (!previous.some((candidate) => tryVariant(candidate, variant, at, dir).length === 0)) {
          problems.push(`${at} variant ${index + 1} is incompatible with older clients`);
        }
      }
    }
    const candidates = variantsOf(now) ?? [now];
    (variantsOf(was) ?? []).forEach((variant, index) => problems.push(...matchVariant(variant, candidates, at, index, dir)));
    return problems;
  }

  function tryVariant(before: Schema, after: Schema, at: string, dir: Direction) {
    const saved = seen;
    seen = new Set(saved);
    const problems = compare(before, after, at, dir);
    seen = saved;
    return problems;
  }

  function matchVariant(variant: Schema, candidates: Schema[], at: string, index: number, dir: Direction) {
    const tag = tagOf(variant);
    if (tag) {
      const { name, value } = tag;
      const label = `${at}{${name}=${JSON.stringify(value)}}`;
      const match = candidates.find((candidate) => {
        const field = deref(candidate, defs).properties?.[name];
        return field && (valuesOf(deref(field, defs)) ?? []).some((other) => JSON.stringify(other) === JSON.stringify(value));
      });
      return match ? compare(variant, match, label, dir) : [`${label} was removed`];
    }
    const label = `${at}|${index}`;
    let best: string[] | undefined;
    for (const candidate of candidates) {
      const problems = tryVariant(variant, candidate, label, dir);
      if (problems.length === 0) return problems;
      if (!best || problems.length < best.length) best = problems;
    }
    return best ?? [`${label} was removed`];
  }

  const current = new Map(schema.commands.map((command) => [command.name, command]));
  const problems: string[] = [];
  for (const command of shipped.commands) {
    const next = current.get(command.name);
    if (!next) {
      problems.push(`${command.name} was removed`);
      continue;
    }
    for (const key of ["method", "path"] as const) {
      if (command[key] !== next[key]) problems.push(`${command.name} changed ${key} from ${String(command[key])} to ${String(next[key])}`);
    }
    const bodyless = deref(command.input, oldDefs).type === "null" && deref(next.input, defs).type === "null";
    if (!bodyless && inputLocation(command) !== inputLocation(next)) {
      problems.push(`${command.name} now expects input in the ${inputLocation(next)}`);
    }
    for (const part of ["params", "input", "output", "error"] as const) {
      const dir = part === "params" || part === "input" ? "in" : "out";
      problems.push(...compare(command[part] ?? true, next[part] ?? true, `${command.name} ${part}`, dir));
    }
  }
  for (const [part, dir] of [["events", "out"], ["errors", "out"], ["serverFrames", "out"], ["clientFrames", "in"]] as const) {
    const before = shipped[part];
    if (before) problems.push(...compare(before, schema[part] ?? true, part, dir));
  }
  return problems;
}

const shipped = baseline();
const { protocol } = schema;
if (protocol === undefined || !Number.isInteger(protocol)) throw new Error("api-gen: src/api/api.schema.json must record the dashboard protocol");
const expired = Object.keys(deprecations).filter((deprecated) => Number(deprecated) !== protocol);
if (expired.length > 0) {
  console.error(`api-gen: the dashboard protocol is ${protocol}, so delete the deprecations for ${expired.join(", ")} from ui/scripts/api-gen.ts.`);
  process.exit(1);
}
if (shipped) {
  const deprecated = new Set((deprecations[protocol] ?? []).map((name) => `${name} was removed`));
  const problems = removals(shipped).filter((problem) => !deprecated.has(problem));
  if (problems.length > 0) {
    const bumped = protocol > (shipped.protocol ?? 0);
    for (const problem of problems) console.error(`api-gen: ${problem}`);
    if (!bumped) {
      console.error(
        `api-gen: ${problems.length} change(s) break the API used by open dashboards from ${baselineRef}. Restore compatibility, list a removal in deprecations in ui/scripts/api-gen.ts once every shipped dashboard on this protocol is known to cope without it, or for a deliberate break bump DASHBOARD_PROTOCOL in crates/remote-app/src/gateway.rs so laptops and remotes on either side of it stop connecting.`,
      );
      process.exit(1);
    }
    console.warn(`api-gen: ${problems.length} change(s) break the API from ${baselineRef}, allowed because the dashboard protocol went from ${shipped.protocol ?? "unrecorded"} to ${protocol}.`);
  }
}

const typeName = (name: string) =>
  name
    .split(/[^A-Za-z0-9]+/)
    .filter(Boolean)
    .map((word) => word[0].toUpperCase() + word.slice(1))
    .join("");
const prop = (name: string) => (/^[A-Za-z_$][\w$]*$/.test(name) ? name : JSON.stringify(name));
function group(type: string) {
  let top = type;
  while (/\{[^{}]*\}|\([^()]*\)|\[[^[\]]*\]/.test(top)) top = top.replace(/\{[^{}]*\}|\([^()]*\)|\[[^[\]]*\]/g, "");
  return /[|&]/.test(top) ? `(${type})` : type;
}

function union(types: string[]) {
  const unique = [...new Set(types)];
  return unique.includes("unknown") ? "unknown" : unique.join(" | ");
}

function resolve(schema: Schema | undefined): SchemaObject | undefined {
  const name = refName(schema);
  const target = name ? defs[name] : schema;
  return typeof target === "object" ? target : undefined;
}

function ts(schema: Schema | undefined): string {
  if (schema === undefined || schema === true) return "unknown";
  if (schema === false) return "never";
  const name = refName(schema);
  if (name) {
    if (!(name in defs)) throw new Error(`api-gen: ${schema.$ref} has no definition`);
    return typeName(name);
  }
  if ("const" in schema) return JSON.stringify(schema.const);
  if (schema.enum) return union(schema.enum.map((value) => JSON.stringify(value)));
  const alternatives = schema.anyOf ?? schema.oneOf;
  if (alternatives) {
    const base = "type" in schema || "properties" in schema ? [ts({ ...schema, anyOf: undefined, oneOf: undefined })] : [];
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
    case "string": {
      const prefix = /^\^([\w:/-]+)$/.exec(schema.pattern ?? "")?.[1];
      return prefix ? `\`${prefix}\${string}\`` : "string";
    }
    case "array":
      return schema.prefixItems
        ? `[${schema.prefixItems.map((item) => ts(item)).join(", ")}]`
        : `${group(ts(schema.items))}[]`;
    case "object":
      return objectType(schema);
    default:
      return schema.properties ? objectType(schema) : "unknown";
  }
}

function objectType(schema: SchemaObject) {
  const required = new Set(schema.required ?? []);
  const fields = Object.entries(schema.properties ?? {}).map(
    ([name, value]) => `${prop(name)}${required.has(name) ? "" : "?"}: ${ts(value)}`,
  );
  const extra = schema.additionalProperties;
  if (fields.length === 0) {
    if (typeof extra === "object") return `Record<string, ${ts(extra)}>`;
    return extra === false ? "Record<string, never>" : "Record<string, unknown>";
  }
  return `{ ${fields.join("; ")} }`;
}

function namedEvents(events: Schema) {
  const variants = resolve(events)?.oneOf ?? resolve(events)?.anyOf ?? [];
  return variants.map((variant) => {
    const fields = resolve(variant)?.properties;
    const name = resolve(fields?.event);
    const event = name?.const ?? name?.enum?.[0];
    if (typeof event !== "string") throw new Error("api-gen: an event variant has no name");
    return { name: event, type: ts(fields?.data) };
  });
}

const lines: string[] = [];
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

lines.push(`export const dashboardProtocol = ${protocol};`, "");
lines.push(`export const restartRefused = ${JSON.stringify(schema.restartRefused)};`, "");

lines.push("export const commands = {");
for (const command of schema.commands.filter((command) => command.method)) {
  const query = command.query ? ", query: true" : "";
  lines.push(`  ${JSON.stringify(command.name)}: { method: ${JSON.stringify(command.method)}, path: ${JSON.stringify(command.path)}${query} },`);
}
lines.push("} as const;", "");

const routes = new Map<string, { path: string; output?: Schema }>();
for (const { path, output } of schema.routes) {
  const parts = path.replace(schema.apiPrefix, "/").slice(1).split("/");
  const last = (parts.pop() ?? "").replace(/[{*}]/g, "");
  const name = [...parts.filter((part) => !part.startsWith("{")), last].join(".");
  const taken = routes.get(name);
  if (taken) throw new Error(`api-gen: ${path} and ${taken.path} would both be named ${name}`);
  routes.set(name, { path, output });
}
lines.push(`export const apiPrefix = ${JSON.stringify(schema.apiPrefix)};`, "");
lines.push("export interface Routes {");
for (const [name, { path, output }] of routes) {
  const params = [...path.matchAll(/\{\*?(\w+)\}/g)].map(([, param]) => `${param}: string`);
  lines.push(`  ${JSON.stringify(name)}: { params: ${params.length ? `{ ${params.join("; ")} }` : "null"}; output: ${ts(output)} };`);
}
lines.push("}", "");
lines.push("export const routes = {");
for (const [name, { path }] of routes) lines.push(`  ${JSON.stringify(name)}: ${JSON.stringify(path)},`);
lines.push("} as const;", "");

if (schema.events) {
  const events = namedEvents(schema.events);
  lines.push("export interface UiEventMap {", ...events.map(({ name, type }) => `  ${JSON.stringify(name)}: ${type};`), "}", "");
  lines.push(`export const uiEventNames = ${JSON.stringify(events.map(({ name }) => name))} as const;`, "");
}

const generated = `${lines.join("\n").trimEnd()}\n`;

if (check) {
  let current = "";
  try {
    current = readFileSync(outFile, "utf8");
  } catch {
    current = "";
  }
  if (current !== generated) {
    console.error("ui/src/api/api.gen.ts is stale: run `pnpm --dir ui api:gen` and commit the result.");
    process.exit(1);
  }
} else {
  writeFileSync(outFile, generated);
}
