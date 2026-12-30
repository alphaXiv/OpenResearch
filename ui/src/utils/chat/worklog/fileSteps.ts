import { ltr } from "@/utils/i18n";
import { m } from "@/paraglide/messages.js";
import type { ShellInvocation, ShellSegment } from "./shell";
import { phrases, plain, RANK, type Step, type StepContext } from "./step";
import { baseName, fileGlyph, fileLike, fileTarget, IMAGE_FILE, looseTarget, optionValue, plainTarget } from "./stepTargets";

const READERS = new Set(["cat", "bat", "batcat", "less", "more", "nl", "head", "tail", "jq", "yq", "xxd", "hexdump", "od", "strings", "awk", "gawk", "cut", "sort", "uniq", "column", "tac", "file", "stat", "shasum", "sha256sum", "md5", "md5sum", "plutil", "pdftotext", "csvlook"]);
const SEARCHERS = new Set(["rg", "grep", "egrep", "fgrep", "ag", "ack", "git-grep"]);

export function harnessOutputFile(path: string): boolean {
  return /[\\/]tasks[\\/][\w-]+\.output$/.test(path) || /[\\/]tool-results[\\/][^\\/]+$/.test(path);
}

export function writeStep(target: string, at: number, context: StepContext): Step {
  const resolved = fileTarget(target, at, context);
  return { kind: "edit", icon: "file-pen", rank: RANK.edit, phrase: phrases.wrote, targets: [resolved], writes: resolved.file?.path };
}

export function readStep(invocation: ShellInvocation, segment: ShellSegment, at: number, context: StepContext): Step | null {
  const { name, args } = invocation;
  if (name === "sed" && !args.some((arg) => /^-[a-zA-Z]*i/.test(arg) || arg.startsWith("--in-place"))) {
    return readFiles(sedFiles(args), at, context);
  }
  if (!READERS.has(name)) return null;
  if (name === "cat" && segment.heredoc !== undefined) return null;
  const files: string[] = [];
  const valued = new Set(["-n", "--lines", "-c", "--bytes", "--pid", "-s", "-v", "-F", "-f", "-d", "-k", "-t", "-w", "-o", "--arg", "--argjson", "--slurpfile", "--rawfile"]);
  let program = name === "jq" || name === "yq" || name === "awk" || name === "gawk";
  for (let index = 0; index < args.length; index++) {
    const arg = args[index];
    if (arg === "--") {
      files.push(...args.slice(index + 1));
      break;
    }
    if (name !== "cat" && valued.has(arg)) {
      index += arg === "--arg" || arg === "--argjson" || arg === "--slurpfile" || arg === "--rawfile" ? 2 : 1;
      continue;
    }
    if (arg.startsWith("-") && arg !== "-") continue;
    if (program) {
      program = false;
      continue;
    }
    files.push(arg);
  }
  return readFiles(files, at, context);
}

function sedFiles(args: string[]): string[] {
  let index = 0;
  let scriptGiven = false;
  while (index < args.length && args[index].startsWith("-")) {
    const option = args[index++];
    if (["-e", "--expression", "-f", "--file"].includes(option)) {
      scriptGiven = true;
      index++;
    }
  }
  if (!scriptGiven) index++;
  return args.slice(index).filter((arg) => !arg.startsWith("-"));
}

function readFiles(candidates: string[], at: number, context: StepContext): Step | null {
  const targets = candidates.flatMap((candidate) => looseTarget(candidate, at, context) ?? []);
  if (targets.length === 0) return null;
  if (targets.every((target) => harnessOutputFile(target.file?.path ?? target.name))) {
    return plain("read", "scroll", RANK.read, m.activity_read_background_output(), m.activity_reading_background_output());
  }
  const read = targets.filter((target) => !harnessOutputFile(target.file?.path ?? target.name));
  const images = read.every((target) => IMAGE_FILE.test(target.name));
  return { kind: "read", icon: images ? "image" : fileGlyph(read[0].name), rank: RANK.read, phrase: images ? phrases.viewed : phrases.read, targets: read };
}

export function editStep(invocation: ShellInvocation, segment: ShellSegment, at: number, context: StepContext): Step | null {
  const { name, args } = invocation;
  const edited = (paths: string[]): Step | null => {
    const targets = paths.flatMap((path) => plainTarget(path) ?? []).map((path) => fileTarget(path, at, context));
    return targets.length > 0 ? { kind: "edit", icon: "file-pen", rank: RANK.edit, phrase: phrases.edited, targets } : null;
  };
  if (name === "sed" && args.some((arg) => /^-[a-zA-Z]*i/.test(arg) || arg.startsWith("--in-place"))) {
    // BSD sed takes the backup suffix as the next word, often an empty one.
    const words = args.filter((arg) => arg !== "");
    return edited(sedFiles(words.filter((arg) => !/^-[a-zA-Z]*i/.test(arg) && !arg.startsWith("--in-place"))));
  }
  if (name === "perl" && args.some((arg) => /^-\w*i/.test(arg))) {
    const script = args.findIndex((arg) => /^-\w*e$/.test(arg));
    return edited(script >= 0 ? args.slice(script + 2).filter((arg) => !arg.startsWith("-")) : []);
  }
  if (name === "apply_patch" || (name === "git" && args[0] === "apply")) {
    return edited(patchFiles(segment.heredoc ?? args.find((arg) => arg.includes("*** ")) ?? ""));
  }
  return null;
}

export function patchFiles(patch: string): string[] {
  const files = new Set<string>();
  for (const match of patch.matchAll(/^(?:\*\*\* (?:Add|Update|Delete) File: |\+\+\+ b\/)(.+)$/gm)) files.add(match[1].trim());
  return [...files];
}

export function searchStep(invocation: ShellInvocation, at: number, context: StepContext): Step | null {
  const { name, args } = invocation;
  if (name === "ls" || name === "tree" || name === "exa" || name === "eza" || (name === "rg" && args.includes("--files")) || name === "fd" || name === "find" || (name === "git" && args[0] === "ls-files") || (name === "jj" && args[0] === "file" && args[1] === "list")) {
    return listStep(invocation);
  }
  const search = SEARCHERS.has(name) ? args : name === "git" && args[0] === "grep" ? args.slice(1) : null;
  if (!search) return null;
  const valued = new Set(["-e", "--regexp", "-f", "--file", "-g", "--glob", "-t", "--type", "-T", "--type-not", "-m", "--max-count", "-A", "-B", "-C", "--context", "--after-context", "--before-context", "--include", "--exclude", "--exclude-dir", "-M", "--max-columns", "--color", "--colors", "-j", "--threads", "--sort", "--max-depth", "-d"]);
  let pattern: string | null = null;
  const paths: string[] = [];
  for (let index = 0; index < search.length; index++) {
    const arg = search[index];
    if ((arg === "-e" || arg === "--regexp") && pattern === null) {
      pattern = search[++index] ?? null;
      continue;
    }
    if (valued.has(arg)) {
      index++;
      continue;
    }
    if (arg === "--") {
      if (pattern === null) pattern = search[++index] ?? null;
      paths.push(...search.slice(index + 1));
      break;
    }
    if (arg.startsWith("-")) continue;
    if (pattern === null) pattern = arg;
    else paths.push(arg);
  }
  if (!pattern) return plain("search", "search", RANK.search, m.activity_searched_code(), m.activity_searching_code());
  const only = paths.length === 1 ? plainTarget(paths[0]) : null;
  const quoted = ltr(pattern);
  if (only && only !== ".") {
    const target = fileTarget(only, at, context);
    return {
      kind: "search",
      icon: "search",
      rank: RANK.search,
      label: m.activity_searched_target_for({ target: ltr(target.name), pattern: quoted }),
      progress: m.activity_searching_target_for({ target: ltr(target.name), pattern: quoted }),
      targets: fileLike(only) && /\.[A-Za-z0-9]+$/.test(target.name) ? [target] : undefined,
    };
  }
  return plain("search", "search", RANK.search, m.activity_searched_code_for({ pattern: quoted }), m.activity_searching_code_for({ pattern: quoted }));
}

function listStep({ name, args }: ShellInvocation): Step {
  const values = new Set(["-g", "--glob", "-t", "--type", "-e", "--extension", "-d", "--max-depth", "-L", "-I", "-maxdepth", "-mindepth", "-type", "-size", "-mtime", "-newer", "-user", "-perm"]);
  const matching = (pattern: string | undefined) => pattern
    ? plain("search", "folder-search", RANK.list, m.activity_listed_files_matching({ pattern: ltr(pattern) }), m.activity_listing_files_matching({ pattern: ltr(pattern) }))
    : null;
  if (name === "find") {
    const root = plainTarget(args.find((arg) => !arg.startsWith("-")));
    return matching(optionValue(args, "-name", "-iname", "-path", "-ipath")) ?? listedDirectory(root);
  }
  if (name === "rg" || name === "fd") {
    const fdPattern = name === "fd" ? args.find((arg) => !arg.startsWith("-")) : undefined;
    return matching(optionValue(args, "-g", "--glob") ?? fdPattern) ?? listedDirectory(null);
  }
  const positional: string[] = [];
  for (let index = 0; index < args.length; index++) {
    if (values.has(args[index])) index++;
    else if (!args[index].startsWith("-")) positional.push(args[index]);
  }
  if (name === "git" || name === "jj") return listedDirectory(null);
  return positional.length === 1 ? listedDirectory(plainTarget(positional[0])) : listedDirectory(null);
}

function listedDirectory(directory: string | null): Step {
  if (!directory || directory === "." || directory === "./") {
    return plain("search", "folder-search", RANK.list, m.chat_panel_listed_files(), m.activity_listing_files());
  }
  return { kind: "search", icon: "folder-search", rank: RANK.list, phrase: phrases.listed, targets: [{ name: baseName(directory) || directory }] };
}
