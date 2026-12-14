import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";

const schemaFile = new URL("../src/api.schema.json", import.meta.url);
const outFile = new URL("../src/api.gen.ts", import.meta.url);
const check = process.argv.includes("--check");
const baselineRef = process.argv.find((arg) => arg.startsWith("--baseline="))?.slice("--baseline=".length) ?? "origin/main";
const allowed = new Set(
  process.argv.filter((arg) => arg.startsWith("--allow-removal=")).map((arg) => arg.slice("--allow-removal=".length)),
);

const schema = JSON.parse(readFileSync(schemaFile, "utf8"));
const defs = schema.$defs ?? {};

function git(...args) {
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
  try {
    return JSON.parse(git("show", `${baselineRef}:ui/src/api.schema.json`));
  } catch {
    console.warn(`api-gen: ${baselineRef} has no ui/src/api.schema.json, so there are no shipped fields to check.`);
    return undefined;
  }
}

const valuesOf = (node) => ("const" in node ? [node.const] : node.enum);
const typesOf = (node) => (node.type === undefined ? undefined : [node.type].flat());
const accepts = (types, type) => types.includes(type) || (type === "integer" && types.includes("number"));
const variantsOf = (node) => node.oneOf ?? node.anyOf;
const refName = (node) => node?.$ref?.split("/").pop();

function removals(shipped) {
  const oldDefs = shipped.$defs ?? {};
  const seen = new Set();
  const deref = (node, from) => {
    let current = node;
    for (let step = 0; current?.$ref && step < 32; step++) current = from[refName(current)];
    return current && typeof current === "object" ? current : {};
  };
  const tagOf = (variant) =>
    Object.entries(deref(variant, oldDefs).properties ?? {})
      .map(([name, field]) => [name, valuesOf(deref(field, oldDefs))])
      .find(([, values]) => values?.length === 1);

  function compare(before, after, at, dir) {
    if (refName(before) && refName(after)) {
      const pair = `${dir}:${refName(before)}>${refName(after)}`;
      if (seen.has(pair)) return [];
      seen.add(pair);
    }
    const was = deref(before, oldDefs);
    const now = deref(after, defs);
    const problems = [];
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
    if (beforeValues && afterValues) {
      for (const value of beforeValues) {
        if (!afterValues.some((other) => JSON.stringify(other) === JSON.stringify(value))) {
          problems.push(`${at} no longer allows ${JSON.stringify(value)}`);
        }
      }
    }
    for (const [part, suffix] of [["items", "[]"], ["additionalProperties", "{}"]]) {
      if (typeof was[part] === "object" && typeof now[part] === "object") problems.push(...compare(was[part], now[part], `${at}${suffix}`, dir));
    }
    (was.allOf ?? []).forEach((part, index) => {
      if (now.allOf?.[index]) problems.push(...compare(part, now.allOf[index], `${at}&${index}`, dir));
    });
    const candidates = variantsOf(now) ?? [now];
    (variantsOf(was) ?? []).forEach((variant, index) => problems.push(...matchVariant(variant, candidates, at, index, dir)));
    return problems;
  }

  function matchVariant(variant, candidates, at, index, dir) {
    const tag = tagOf(variant);
    if (tag) {
      const [name, [value]] = tag;
      const label = `${at}{${name}=${JSON.stringify(value)}}`;
      const match = candidates.find((candidate) => {
        const field = deref(candidate, defs).properties?.[name];
        return field && (valuesOf(deref(field, defs)) ?? []).some((other) => JSON.stringify(other) === JSON.stringify(value));
      });
      return match ? compare(variant, match, label, dir) : [`${label} was removed`];
    }
    const label = `${at}|${index}`;
    let best;
    for (const candidate of candidates) {
      const snapshot = new Set(seen);
      const problems = compare(variant, candidate, label, dir);
      seen.clear();
      for (const pair of snapshot) seen.add(pair);
      if (problems.length === 0) return problems;
      if (!best || problems.length < best.length) best = problems;
    }
    return best ?? [`${label} was removed`];
  }

  const current = new Map(schema.commands.map((command) => [command.name, command]));
  const problems = [];
  for (const command of shipped.commands) {
    if (allowed.has(command.name)) continue;
    const next = current.get(command.name);
    if (!next) {
      problems.push(`${command.name} was removed`);
      continue;
    }
    for (const part of ["params", "input", "output", "error"]) {
      const dir = part === "params" || part === "input" ? "in" : "out";
      problems.push(...compare(command[part] ?? true, next[part] ?? true, `${command.name} ${part}`, dir));
    }
  }
  for (const part of ["events", "errors"]) {
    if (!allowed.has(part) && shipped[part]) problems.push(...compare(shipped[part], schema[part] ?? true, part, "out"));
  }
  return problems;
}

const shipped = baseline();
if (shipped) {
  const problems = removals(shipped);
  if (problems.length > 0) {
    for (const problem of problems) console.error(`api-gen: ${problem}`);
    console.error(
      `api-gen: ${problems.length} change(s) remove, retype or newly require fields that ${baselineRef} already ships, and open dashboards from that build still send or read them. Keep the field optional, or, for a deliberate break, pass --allow-removal=<command> for each command named above.`,
    );
    process.exit(1);
  }
}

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
    case "string": {
      const prefix = /^\^([\w:/-]+)$/.exec(schema.pattern ?? "")?.[1];
      return prefix ? `\`${prefix}\${string}\`` : "string";
    }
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
