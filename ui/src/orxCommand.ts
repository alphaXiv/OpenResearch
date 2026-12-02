export type LitSource = "alphaxiv" | "openalex" | "biorxiv" | "pubmed";

export type OrxLitCall =
  | { kind: "paper"; source: LitSource; id?: string }
  | {
      kind: "discover";
      source: LitSource;
      strategy: "keyword" | "embedding" | "openalex" | "biorxiv" | "pubmed";
      query?: string;
    };

export function containsShellGlob(value: string): boolean {
  return ["*", "?", "[", "]", "{", "}"].some((token) => value.includes(token));
}

function asSource(value: string | undefined): LitSource | undefined {
  return value === "alphaxiv" || value === "openalex" || value === "biorxiv" || value === "pubmed"
    ? value
    : undefined;
}

function detectPaperSource(id: string): LitSource {
  const value = id.trim();
  const lower = value.toLowerCase();
  if (lower.includes("biorxiv.org")) return "biorxiv";
  if (lower.includes("openalex.org")) return "openalex";
  if (
    lower.includes("pubmed.ncbi.nlm.nih.gov") ||
    lower.includes("ncbi.nlm.nih.gov/pubmed") ||
    lower.startsWith("pmid:")
  ) return "pubmed";
  const doi = value.match(/10\.\d+\/\S+/);
  if (doi) return doi[0].startsWith("10.1101/") ? "biorxiv" : "openalex";
  const last = value.split("/").pop() ?? "";
  if (/^W\d+$/i.test(last)) return "openalex";
  if (/^\d{1,9}$/.test(value)) return "pubmed";
  return "alphaxiv";
}

/** Shell-style tokens; strict parsing rejects incomplete commands and shell operations. */
export function shellWords(input: string, hideShellExpansions = false, requireWholeCommand = false): string[] {
  const words: string[] = [];
  let word = "";
  let hasWord = false;
  let hasExpansion = false;
  let quote: '"' | "'" | null = null;

  const push = () => {
    if (hasWord) words.push(hideShellExpansions && hasExpansion ? "" : word);
    word = "";
    hasWord = false;
    hasExpansion = false;
  };

  for (let index = 0; index < input.length; index++) {
    const char = input[index];
    if (char === "\\" && quote !== "'") {
      if (requireWholeCommand && !quote && /^[A-Za-z]:/.test(word)) {
        word += char;
        hasWord = true;
        continue;
      }
      const next = input.at(index + 1);
      const escapesInDoubleQuotes = next !== undefined && ["$", "`", '"', "\\", "\n"].includes(next);
      if (quote === '"' && !escapesInDoubleQuotes) {
        word += char;
        hasWord = true;
        continue;
      }
      if (next === undefined) {
        if (requireWholeCommand) throw new SyntaxError("Incomplete escape");
        word += char;
        hasWord = true;
        continue;
      }
      index++;
      if (next !== "\n") {
        word += next;
        hasWord = true;
      }
      continue;
    }
    if (quote !== "'" && (char === "`" || (char === "$" && /[A-Za-z_0-9{(?#@$!*-]/.test(input[index + 1] ?? "")))) {
      if (requireWholeCommand) throw new SyntaxError("Shell expansion is not a launch argument");
      hasExpansion = true;
    }
    if (quote) {
      if (char === quote) quote = null;
      else word += char;
      hasWord = true;
      continue;
    }
    if (char === '"' || char === "'") {
      quote = char;
      hasWord = true;
      continue;
    }
    if (char === "|" || char === ";" || char === ">" || char === "&") {
      if (requireWholeCommand) throw new SyntaxError("Expected one command");
      break;
    }
    if (requireWholeCommand && "<>()\r\n\0".includes(char)) throw new SyntaxError("Expected one command");
    if (/\s/.test(char)) push();
    else {
      word += char;
      hasWord = true;
    }
  }
  if (requireWholeCommand && quote) throw new SyntaxError("Unclosed quote");
  push();
  return words;
}

/** Remove quotes only when they make the entire body one shell word. */
export function unwrapShellBody(input: string): string {
  const first = input[0];
  if ((first === '"' || first === "'") && input.at(-1) === first) {
    const words = shellWords(input);
    if (words.length === 1) return words[0];
  }
  return input;
}

/** orx by any name it ships under: `orx`, or the desktop app's `OpenResearch` it links to. */
export function isOrxExecutable(word: string): boolean {
  return /^(?:orx|OpenResearch)(?:\.exe)?$/i.test(word.split(/[\\/]/).pop() ?? "");
}

/** The argv after an `orx` executable in shell command position. */
export function orxArgvFromTokens(tokens: readonly string[]): string[] | null {
  let index = 0;
  while (["do", "then", "else", "if", "while", "until"].includes(tokens[index])) index++;
  while (/^[A-Za-z_][A-Za-z0-9_]*=/.test(tokens[index] ?? "")) index++;
  if (tokens[index] === "env") {
    index++;
    while (tokens[index]?.startsWith("-") || /^[A-Za-z_][A-Za-z0-9_]*=/.test(tokens[index] ?? "")) {
      index++;
    }
  }
  if (tokens[index] === "command") {
    index++;
    if (["-v", "-V"].includes(tokens[index])) return null;
    while (tokens[index]?.startsWith("-")) index++;
  }
  if (!isOrxExecutable(tokens[index] ?? "")) return null;
  return tokens.slice(index + 1);
}

export function orxArgv(command: string | readonly string[]): string[] | null {
  return orxArgvFromTokens(typeof command === "string" ? shellWords(command) : command);
}

export function shellWrapperBody(argv: readonly string[]): string | null {
  const shell = argv[0]?.split("/").pop();
  if (!shell || !["sh", "bash", "zsh"].includes(shell) || argv[1] !== "-lc") return null;
  return argv[2] ?? null;
}

/** Match an `orx` argv prefix regardless of whether Codex quoted every token. */
export function orxArgsMatch(command: string | readonly string[], args: string): boolean {
  const argv = orxArgv(command);
  if (argv === null) return false;
  // Each `\s+`-separated fragment is one argv-token regex, never a literal space.
  const patterns = args.split("\\s+");
  return patterns.every(
    (pattern, index) => {
      const token = argv.at(index);
      return token !== undefined && new RegExp(`^(?:${pattern})$`, "i").test(token);
    },
  );
}

/** Parse the first literature command from a shell segment. */
export function parseOrxLit(command: string | readonly string[]): OrxLitCall | null {
  const argv = orxArgvFromTokens(typeof command === "string" ? shellWords(command, true) : command);
  if (!argv) return null;
  const kind = argv[0];
  if (kind !== "paper" && kind !== "discover") return null;

  let source: LitSource | undefined;
  const positionals: string[] = [];
  const valueFlags = new Set([
    "--limit",
    "--published-after",
    "--published-before",
    "--prioritize",
  ]);
  for (let index = 1; index < argv.length; index++) {
    const token = argv[index];
    if (token === "--source") {
      source = asSource(argv[++index]);
      continue;
    }
    if (token.startsWith("--source=")) {
      source = asSource(token.slice("--source=".length));
      continue;
    }
    if (valueFlags.has(token)) {
      if (!argv[index + 1]?.startsWith("--")) index++;
      continue;
    }
    if (token.startsWith("--")) continue;
    positionals.push(token);
  }

  if (kind === "paper") {
    const id = positionals[0];
    return {
      kind,
      source: source ?? (id ? detectPaperSource(id) : "alphaxiv"),
      id,
    };
  }

  const strategy = positionals[0];
  if (
    strategy !== "keyword" &&
    strategy !== "embedding" &&
    strategy !== "openalex" &&
    strategy !== "biorxiv" &&
    strategy !== "pubmed"
  ) return null;
  const discoverSource = strategy === "openalex" || strategy === "biorxiv" || strategy === "pubmed"
    ? strategy
    : "alphaxiv";
  return { kind, source: discoverSource, strategy, query: positionals[1] || undefined };
}

/** The orx executable as a script names it: `orx`, or a path to `orx` or the desktop app's `OpenResearch`, quoted or not. */
const ORX_WORD = String.raw`["']?(?:[^\s"';&|()]*[\\/])?(?:orx|OpenResearch)(?:\.exe)?["']?`;

export function recordedDiscoveryQueries(command: string, output: string, strategy: string): string[] {
  const headings = new Set(output.split(/\r?\n/).filter((line) => line.startsWith("=== ")).map((line) => line.slice(4)));
  const queries: string[] = [];
  for (const loop of command.matchAll(/\bfor\s+([A-Za-z_][A-Za-z0-9_]*)\s+in\s+([^;\n]+);\s*do\b([\s\S]*?)\bdone\b/g)) {
    const [, variable, values, body] = loop;
    const search = new RegExp(`(?:^|[;\\n])\\s*${ORX_WORD}\\s+discover\\s+${strategy}\\s+"?\\$${variable}"?(?=\\s|[;|]|$)`);
    if (!search.test(body) || !body.includes(`echo "=== $${variable}"`)) continue;
    const literals = shellWords(values, true);
    for (const query of literals) {
      if (query && headings.has(query)) queries.push(query);
    }
  }
  return queries;
}

/** The papers a `for` loop reads with `orx paper "$var"`: the loop's literal values. */
export function loopPaperIds(command: string): string[] {
  const ids: string[] = [];
  for (const loop of command.matchAll(/\bfor\s+([A-Za-z_][A-Za-z0-9_]*)\s+in\s+([^;\n]+);\s*do\b([\s\S]*?)\bdone\b/g)) {
    const [, variable, values, body] = loop;
    if (!new RegExp(`(?:^|[;\\n&|(]|\\s)${ORX_WORD}\\s+paper\\s+"?\\$\\{?${variable}\\}?"?(?=\\s|[;|&)]|$)`).test(body)) continue;
    ids.push(...shellWords(values, true).filter(Boolean));
  }
  return ids;
}
