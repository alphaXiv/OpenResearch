import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";

const schemaFile = new URL("../src/api.schema.json", import.meta.url);
const outFile = new URL("../src/api.gen.ts", import.meta.url);
const check = process.argv.includes("--check");
const baselineRef = process.argv.find((arg) => arg.startsWith("--baseline="))?.slice("--baseline=".length) ?? "origin/main";

const deprecations = {
  10: [
    "chat.milestone",
    "chats.report",
    "chats.report.markRead",
    "chats.report.models",
    "chats.report.refresh",
    "chats.report.setEnabled",
    "chats.report.setModel",
    "remote.update",
    "settings.uiState.get output.statusForNewChats",
    "settings.uiState.set input.statusForNewChats",
    'events{event="chat.report"}',
  ],
};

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
  if (!git("ls-tree", "--name-only", baselineRef, "--", "src/api.schema.json").trim()) {
    console.warn(`api-gen: ${baselineRef} has no ui/src/api.schema.json, so there are no shipped fields to check.`);
    return undefined;
  }
  const shipped = JSON.parse(git("show", `${baselineRef}:ui/src/api.schema.json`));
  if (!Array.isArray(shipped?.commands) || !shipped.commands.length) {
    throw new Error(`api-gen: ${baselineRef}:ui/src/api.schema.json must contain a nonempty commands array`);
  }
  return shipped;
}

const valuesOf = (node) => ("const" in node ? [node.const] : node.enum);
const typesOf = (node) => (node.type === undefined ? undefined : [node.type].flat());
const accepts = (types, type) => types.includes(type) || (type === "integer" && types.includes("number"));
const inputLocation = (command) => command.query || command.method === "GET" || command.method === "DELETE" ? "query string" : "request body";
const variantsOf = (node) => node.oneOf ?? node.anyOf;
const refName = (node) => node?.$ref?.split("/").pop();

function removals(shipped) {
  const oldDefs = shipped.$defs ?? {};
  let seen = new Set();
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
    for (const [part, suffix] of [["items", "[]"], ["additionalProperties", "{}"]]) {
      if (typeof was[part] === "object" && typeof now[part] === "object") problems.push(...compare(was[part], now[part], `${at}${suffix}`, dir));
    }
    (was.allOf ?? []).forEach((part, index) => {
      if (now.allOf?.[index]) problems.push(...compare(part, now.allOf[index], `${at}&${index}`, dir));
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

  function tryVariant(before, after, at, dir) {
    const saved = seen;
    seen = new Set(saved);
    const problems = compare(before, after, at, dir);
    seen = saved;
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
      const problems = tryVariant(variant, candidate, label, dir);
      if (problems.length === 0) return problems;
      if (!best || problems.length < best.length) best = problems;
    }
    return best ?? [`${label} was removed`];
  }

  const current = new Map(schema.commands.map((command) => [command.name, command]));
  const problems = [];
  for (const command of shipped.commands) {
    const next = current.get(command.name);
    if (!next) {
      problems.push(`${command.name} was removed`);
      continue;
    }
    for (const key of ["method", "path"]) {
      if (command[key] !== next[key]) problems.push(`${command.name} changed ${key} from ${command[key]} to ${next[key]}`);
    }
    const bodyless = deref(command.input, oldDefs).type === "null" && deref(next.input, defs).type === "null";
    if (!bodyless && inputLocation(command) !== inputLocation(next)) {
      problems.push(`${command.name} now expects input in the ${inputLocation(next)}`);
    }
    for (const part of ["params", "input", "output", "error"]) {
      const dir = part === "params" || part === "input" ? "in" : "out";
      problems.push(...compare(command[part] ?? true, next[part] ?? true, `${command.name} ${part}`, dir));
    }
  }
  for (const [part, dir] of [["events", "out"], ["errors", "out"], ["serverFrames", "out"], ["clientFrames", "in"]]) {
    if (shipped[part]) problems.push(...compare(shipped[part], schema[part] ?? true, part, dir));
  }
  return problems;
}

const shipped = baseline();
if (!Number.isInteger(schema.protocol)) throw new Error("api-gen: src/api.schema.json must record the dashboard protocol");
const expired = Object.keys(deprecations).filter((protocol) => Number(protocol) !== schema.protocol);
if (expired.length > 0) {
  console.error(`api-gen: the dashboard protocol is ${schema.protocol}, so delete the deprecations for ${expired.join(", ")} from ui/scripts/api-gen.mjs.`);
  process.exit(1);
}
if (shipped) {
  const deprecated = new Set((deprecations[schema.protocol] ?? []).map((name) => `${name} was removed`));
  const problems = removals(shipped).filter((problem) => !deprecated.has(problem));
  if (problems.length > 0) {
    const bumped = schema.protocol > (shipped.protocol ?? 0);
    const report = bumped ? console.warn : console.error;
    for (const problem of problems) report(`api-gen: ${problem}`);
    if (!bumped) {
      console.error(
        `api-gen: ${problems.length} change(s) break the API used by open dashboards from ${baselineRef}. Restore compatibility, list a removal in deprecations in ui/scripts/api-gen.mjs once every shipped dashboard on this protocol is known to cope without it, or for a deliberate break bump DASHBOARD_PROTOCOL in crates/remote/src/gateway.rs so laptops and remotes on either side of it stop connecting.`,
      );
      process.exit(1);
    }
    console.warn(`api-gen: ${problems.length} change(s) break the API from ${baselineRef}, allowed because the dashboard protocol went from ${shipped.protocol ?? "unrecorded"} to ${schema.protocol}.`);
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

function namedEvents(events) {
  const variants = resolve(events)?.oneOf ?? resolve(events)?.anyOf ?? [];
  return variants.map((variant) => {
    const name = resolve(variant.properties?.event);
    const event = name?.const ?? name?.enum?.[0];
    if (typeof event !== "string") throw new Error("api-gen: an event variant has no name");
    return { name: event, type: ts(variant.properties.data) };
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

lines.push(`export const dashboardProtocol = ${schema.protocol};`, "");
lines.push(`export const restartRefused = ${JSON.stringify(schema.restartRefused)};`, "");

lines.push("export const commands = {");
for (const command of schema.commands.filter((command) => command.method)) {
  const query = command.query ? ", query: true" : "";
  lines.push(`  ${JSON.stringify(command.name)}: { method: ${JSON.stringify(command.method)}, path: ${JSON.stringify(command.path)}${query} },`);
}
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
    console.error("ui/src/api.gen.ts is stale: run `pnpm --dir ui api:gen` and commit the result.");
    process.exit(1);
  }
} else {
  writeFileSync(outFile, generated);
}
