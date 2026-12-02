import { shellWords, unwrapShellBody } from "../orxCommand";

export interface ShellSegment {
  raw: string;
  code: string;
  piped: boolean;
  nested: boolean;
  heredoc?: string;
}

export interface ShellInvocation {
  name: string;
  path: string;
  args: string[];
}

export function shellBody(command: string): string {
  const trimmed = command.trim();
  const wrapped = trimmed.match(/^\/bin\/(?:ba|z)?sh\s+-lc\s+([\s\S]+)$/);
  return unwrapShellBody((wrapped?.[1] ?? trimmed).trim());
}

export function extractHeredocs(script: string): { text: string; bodies: string[] } {
  const lines = script.split("\n");
  const kept: string[] = [];
  const bodies: string[] = [];
  for (let index = 0; index < lines.length; index++) {
    const line = lines[index];
    kept.push(line);
    const code = line
      .replace(/(<<-?\s*)?('[^']*'|"(?:\\.|[^"\\])*")/g, (quoted, opener?: string) => opener ? quoted : '""')
      .replace(/(^|\s)#.*$/, "$1");
    const marker = /(?:^|[^<])<<(-?)\s*(?:'([^'\n]+)'|"([^"\n]+)"|\\?([A-Za-z_][^\s;&|<>()'"]*))/.exec(code);
    if (!marker) continue;
    const [, stripTabs] = marker;
    const delimiter = marker.at(2) ?? marker.at(3) ?? marker[4];
    const end = lines.findIndex((candidate, at) =>
      at > index && (stripTabs ? candidate.replace(/^\t+/, "") : candidate).trimEnd() === delimiter);
    if (end < 0) continue;
    bodies.push(lines.slice(index + 1, end).join("\n"));
    index = end;
  }
  return { text: kept.join("\n"), bodies };
}

export function meaningfulCommand(command: string): string {
  return extractHeredocs(shellBody(command)).text.replace(/[\t\r ]+/g, " ").trim();
}

export function withVariables(command: string): string {
  const assignment = /(?:^|[\s;&|(])(?:export\s+)?([A-Za-z_][A-Za-z0-9_]*)=(?:"([^"]*)"|'([^']*)'|([^\s;&|()"'`]*))(?=[\s;&|)]|$)/g;
  let result = command;
  let from = 0;
  for (let count = 0; count < 64 && result.length <= command.length * 2 + 4096; count++) {
    assignment.lastIndex = from;
    const match = assignment.exec(result);
    if (!match) break;
    const [, name] = match;
    const value = match.at(2) ?? match.at(3) ?? match.at(4) ?? "";
    const end = match.index + match[0].length;
    from = end;
    const reference = `\\$(?:\\{${name}\\}|${name}(?![A-Za-z0-9_]))`;
    if (/[`"'\\;&|<>()\n]|\$\(/.test(value) || new RegExp(reference).test(value)) continue;
    const next = new RegExp(`(?:^|[\\s;&|(])(?:export\\s+)?${name}=`).exec(result.slice(end));
    const until = next ? end + next.index : result.length;
    const scoped = result.slice(end, until).replace(new RegExp(`(")?${reference}(")?`, "g"), (use, open?: string, close?: string) =>
      /\s/.test(value) && !(open && close) ? use : `${open ?? ""}${value}${close ?? ""}`);
    result = result.slice(0, end) + scoped + result.slice(until);
  }
  return result;
}

export function shellSegments(command: string, bodies: string[] = []): ShellSegment[] {
  const segments = splitSegments(command, 0);
  let next = 0;
  for (const segment of segments) {
    if (next < bodies.length && /(?:^|[^<])<<(?!<)/.test(segment.code)) segment.heredoc = bodies[next++];
  }
  return segments;
}

const MAX_NESTING = 8;

function splitSegments(command: string, depth: number): ShellSegment[] {
  const segments: ShellSegment[] = [];
  let raw = "";
  let code = "";
  let quote: "\"" | "'" | null = null;
  let escaped = false;
  let piped = false;
  let nextPiped = false;
  let groups = 0;
  const push = () => {
    if (raw.trim() || code.trim()) {
      segments.push({ raw: raw.trim(), code: code.trim(), piped, nested: false });
    }
    raw = "";
    code = "";
  };
  const scanSubstitution = (start: number): number => {
    let depth = 1;
    let nestedQuote: "\"" | "'" | null = null;
    let nestedEscaped = false;
    for (let index = start; index < command.length; index++) {
      const char = command[index];
      if (nestedEscaped) {
        nestedEscaped = false;
        continue;
      }
      if (char === "\\" && nestedQuote !== "'") {
        nestedEscaped = true;
        continue;
      }
      if (nestedQuote) {
        if (char === nestedQuote) nestedQuote = null;
        continue;
      }
      if (char === "\"" || char === "'") {
        nestedQuote = char;
        continue;
      }
      if (char === "(") depth++;
      if (char === ")" && --depth === 0) return index;
    }
    return command.length - 1;
  };
  const scanBackticks = (start: number): number => {
    let nestedEscaped = false;
    for (let index = start; index < command.length; index++) {
      const char = command[index];
      if (nestedEscaped) {
        nestedEscaped = false;
        continue;
      }
      if (char === "\\") {
        nestedEscaped = true;
        continue;
      }
      if (char === "`") return index;
    }
    return command.length - 1;
  };

  for (let index = 0; index < command.length; index++) {
    const char = command[index];
    if (escaped) {
      raw += char;
      if (!quote) code += char;
      escaped = false;
      continue;
    }
    if (char === "\\" && quote !== "'") {
      raw += char;
      escaped = true;
      continue;
    }
    if (quote) {
      if (quote === "\"" && char === "$" && command[index + 1] === "(") {
        const end = scanSubstitution(index + 2);
        segments.push(...nestedSegments(command.slice(index + 2, end), depth));
        raw += command.slice(index, end + 1);
        index = end;
        continue;
      }
      if (quote === "\"" && char === "`") {
        const end = scanBackticks(index + 1);
        segments.push(...nestedSegments(command.slice(index + 1, end), depth));
        raw += command.slice(index, end + 1);
        index = end;
        continue;
      }
      raw += char;
      if (char === quote) quote = null;
      continue;
    }
    if (char === "\"" || char === "'") {
      raw += char;
      quote = char;
      continue;
    }
    if (char === "`") {
      const end = scanBackticks(index + 1);
      segments.push(...nestedSegments(command.slice(index + 1, end), depth));
      raw += command.slice(index, end + 1);
      index = end;
      continue;
    }
    if (char === "$" && command[index + 1] === "(") {
      const end = scanSubstitution(index + 2);
      segments.push(...nestedSegments(command.slice(index + 2, end), depth));
      raw += command.slice(index, end + 1);
      code += command.slice(index, end + 1);
      index = end;
      continue;
    }
    if (char === "&" && (command[index - 1] === ">" || command[index + 1] === ">")) {
      raw += char;
      code += char;
      continue;
    }
    if ((char === "(" && !/^(?:do|then|else|elif|if|while|until|!|time|\{)?$/.test(raw.trim())) || (char === ")" && groups === 0)) {
      raw += char;
      code += char;
      continue;
    }
    if (char === "(") groups++;
    if (char === ")") groups--;
    if (char === "#" && (raw === "" || /\s/.test(raw.at(-1) ?? ""))) {
      while (index + 1 < command.length && command[index + 1] !== "\n") index++;
      continue;
    }
    if (char === ";" || char === "|" || char === "&" || char === "(" || char === ")" || char === "\n") {
      if (char === "|") {
        const pipe = command[index - 1] !== "|" && command[index + 1] !== "|";
        if (command[index - 1] !== "|") nextPiped = pipe;
      } else if (char === "\n" ? raw.trim() !== "" : char !== "&" || command[index - 1] !== "|") {
        nextPiped = false;
      }
      push();
      piped = nextPiped;
      continue;
    }
    raw += char;
    code += char;
  }
  push();
  return segments;
}

function nestedSegments(command: string, depth: number): ShellSegment[] {
  if (depth >= MAX_NESTING) return [];
  return splitSegments(command, depth + 1).map((segment) => ({ ...segment, nested: true }));
}

const WRAPPERS = new Map<string, { values?: string[]; skipsOne?: boolean }>(Object.entries({
  env: { values: ["-u", "-C", "-S", "--unset", "--chdir"] },
  command: {},
  exec: { values: ["-a"] },
  builtin: {},
  nohup: {},
  sudo: { values: ["-u", "-g", "-h", "-p", "-C"] },
  time: {},
  nice: { values: ["-n"] },
  ionice: { values: ["-c", "-n"] },
  caffeinate: { values: ["-t", "-w"] },
  stdbuf: { values: ["-i", "-o", "-e"] },
  unbuffer: {},
  timeout: { values: ["-s", "-k", "--signal", "--kill-after"], skipsOne: true },
  gtimeout: { values: ["-s", "-k", "--signal", "--kill-after"], skipsOne: true },
  xargs: { values: ["-n", "-I", "-P", "-L", "-d", "-s", "-E", "-a", "--max-args", "--max-procs", "--delimiter", "--replace"] },
  npx: { values: ["-p", "--package"] },
  bunx: {},
  uvx: { values: ["--from", "--with", "--python", "-p"] },
}));

const UV_RUN_VALUES = new Set([
  "--with", "--with-requirements", "--python", "-p", "--project", "--directory", "--group", "--extra",
  "--env-file", "--package", "--index", "--index-url", "--extra-index-url", "--only-group", "--no-group", "-w",
]);

export function shellInvocation(command: string): ShellInvocation | null {
  let words = shellWords(withoutSubstitutions(command));
  const comment = words.findIndex((word) => word.startsWith("#"));
  if (comment >= 0) words = words.slice(0, comment);
  words = withoutRedirections(words, command);
  let index = 0;
  for (;;) {
    while (["do", "then", "else", "elif", "if", "while", "until", "!", "{", "}"].includes(words[index])) index++;
    while (/^[A-Za-z_][A-Za-z0-9_]*\+?=/.test(words[index] ?? "")) index++;
    const word = words.at(index);
    if (word === undefined) return null;
    const name = executableName(word);
    const wrapper = WRAPPERS.get(name);
    if (wrapper) {
      if (name === "command" && ["-v", "-V"].includes(words[index + 1])) break;
      const start = index;
      index++;
      while (words[index]?.startsWith("-") || (name === "env" && /^[A-Za-z_][A-Za-z0-9_]*=/.test(words[index] ?? ""))) {
        if (words[index] === "--") {
          index++;
          break;
        }
        if (wrapper.values?.includes(words[index])) index++;
        index++;
      }
      if (wrapper.skipsOne) index++;
      if (words.at(index) === undefined) return { name, path: word, args: words.slice(start + 1) };
      continue;
    }
    if (name === "uv" && words[index + 1] === "run") {
      index += 2;
      while (words[index]?.startsWith("-")) {
        if (UV_RUN_VALUES.has(words[index])) index++;
        index++;
      }
      continue;
    }
    if (["pnpm", "poetry", "pipenv", "bundle", "mise"].includes(name) && ["exec", "dlx", "run"].includes(words[index + 1])
      && !(name === "pnpm" && words[index + 1] === "run")) {
      index += 2;
      if (words[index] === "--") index++;
      continue;
    }
    if (name === "conda" && words[index + 1] === "run") {
      index += 2;
      while (words[index]?.startsWith("-")) {
        if (["-n", "--name", "-p", "--prefix"].includes(words[index])) index++;
        index++;
      }
      continue;
    }
    break;
  }
  const path = words.at(index);
  if (path === undefined) return null;
  return { name: executableName(path), path, args: words.slice(index + 1) };
}

function withoutSubstitutions(command: string): string {
  let result = "";
  let quote: "\"" | "'" | null = null;
  for (let index = 0; index < command.length; index++) {
    const char = command[index];
    if (char === "\\" && quote !== "'") {
      result += char + (command[index + 1] ?? "");
      index++;
      continue;
    }
    if (quote === "'") {
      if (char === "'") quote = null;
      result += char;
      continue;
    }
    if ((char === "$" && command[index + 1] === "(") || char === "`") {
      let depth = 0;
      let end = index;
      for (; end < command.length; end++) {
        const current = command[end];
        if (char === "`") {
          if (current === "`" && end > index) break;
          continue;
        }
        if (current === "(") depth++;
        else if (current === ")" && --depth === 0) break;
      }
      result += "$_";
      index = end;
      continue;
    }
    if (char === "\"" || char === "'") quote = quote === char ? null : quote ?? char;
    result += char;
  }
  return result;
}

function executableName(word: string): string {
  return word.split("/").pop() || word;
}

function withoutRedirections(words: string[], command: string): string[] {
  const kept: string[] = [];
  for (let index = 0; index < words.length; index++) {
    const word = words[index];
    if (word === "<" || word === "<<" || word === "<<<") {
      index++;
      continue;
    }
    if (word.startsWith("<")) continue;
    kept.push(word);
  }
  if (/^\d$/.test(kept.at(-1) ?? "") && /\d>/.test(command)) kept.pop();
  return kept;
}

export function redirectTarget(segment: ShellSegment): string | null {
  const { raw } = segment;
  let quote: "\"" | "'" | null = null;
  for (let index = 0; index < raw.length; index++) {
    const char = raw[index];
    if (char === "\\" && quote !== "'") {
      index++;
      continue;
    }
    if (quote) {
      if (char === quote) quote = null;
      continue;
    }
    if (char === "\"" || char === "'") {
      quote = char;
      continue;
    }
    if (char !== ">" || /[\d&<>]/.test(raw[index - 1] ?? "")) continue;
    const rest = raw.slice(index + (raw[index + 1] === ">" ? 2 : 1));
    if (rest.startsWith("&")) continue;
    const target = shellWords(rest)[0];
    if (target && !["/dev/null", "/dev/stderr", "/dev/stdout"].includes(target)) return target;
  }
  return null;
}

function resolvePosixPath(base: string, target: string): string | null {
  if (/[$`~]/.test(base) || /[$`~]/.test(target)) return null;
  const absolute = target.startsWith("/") || base.startsWith("/");
  const parts = target.startsWith("/") ? [] : base.split("/").filter(Boolean);
  for (const part of target.split("/")) {
    if (!part || part === ".") continue;
    if (part === "..") {
      if (parts.length > 0 && parts[parts.length - 1] !== "..") parts.pop();
      else if (!absolute) parts.push(part);
      continue;
    }
    parts.push(part);
  }
  const resolved = `${absolute ? "/" : ""}${parts.join("/")}`;
  return resolved || (absolute ? "/" : null);
}

export function segmentFilePath(
  target: string,
  segments: ShellSegment[],
  at: number,
  workdir: string | null,
): string | null {
  if (target.startsWith("/")) return target;
  let directory = workdir ?? "";
  for (let index = 0; index < at; index++) {
    const invocation = shellInvocation(segments[index].raw);
    if (invocation?.name !== "cd") continue;
    const next = invocation.args.find((arg) => !arg.startsWith("-"));
    if (!next) return null;
    const resolved = resolvePosixPath(directory, next);
    if (!resolved) return null;
    directory = resolved;
  }
  return directory ? resolvePosixPath(directory, target) : target;
}
