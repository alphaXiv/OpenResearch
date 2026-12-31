import { fmtDuration } from "@/api/api";
import { fmtNumber, ltr } from "@/utils/i18n";
import { m } from "@/paraglide/messages.js";
import { getLocale } from "@/paraglide/runtime.js";
import type { Glyph } from "@/components/chat/glyphs";
import {
  redirectTarget,
  shellInvocation,
  shellSegments,
  type ShellInvocation,
  type ShellSegment,
} from "./shell";
import { phrases, plain, RANK, type ActivityFile, type Step, type StepContext, type Target, type ToolActivityKind } from "./step";
import { devStep } from "./devSteps";
import { editStep, readStep, searchStep, writeStep } from "./fileSteps";
import { fileLike, fileTarget } from "./stepTargets";
import { systemStep } from "./systemSteps";
import { githubStep, vcsStep } from "./versionControlSteps";

export interface ShellSummary {
  kind: ToolActivityKind;
  icon: Glyph;
  label: string;
  progress: string;
  files: ActivityFile[];
  more: string[];
}

const NOISE = new Set([
  "cd", "pushd", "popd", "echo", "printf", "true", "false", ":", "set", "export", "unset", "local", "declare", "typeset",
  "source", ".", "trap", "shopt", "ulimit", "umask", "exit", "return", "wait", "clear", "pwd", "date", "test", "[", "[[",
  "for", "done", "fi", "esac", "case", "in", "break", "continue", "read", "let", "eval", "alias", "hash", "sleep", "then",
  "else", "do", "function", "select", "tput", "stty", "say", "osascript", "afplay", "basename", "dirname", "realpath",
  "readlink", "seq", "mktemp", "expr", "yes",
]);

export function listNames(names: string[]): string {
  const shown = names.length > 3 ? [...names.slice(0, 3), m.activity_more_names({ count: fmtNumber(names.length - 3) })] : names;
  return new Intl.ListFormat(getLocale(), { type: "conjunction" }).format(shown);
}

export function shellSteps(command: string, bodies: string[], workdir: string | null): Step[] {
  const segments = shellSegments(command, bodies);
  const context: StepContext = { segments, workdir };
  const steps: Step[] = [];
  for (let index = 0; index < segments.length; index++) {
    const step = segmentStep(segments[index], index, context);
    if (step) steps.push(step);
  }
  return steps;
}

function segmentStep(segment: ShellSegment, at: number, context: StepContext): Step | null {
  const head = segment.raw.split(/\s+/, 1)[0];
  if ((head === "while" || head === "until") && context.segments.slice(at + 1).some((next) => shellInvocation(next.raw)?.name === "sleep")) {
    return plain("command", "hourglass", RANK.wait, m.activity_waited_for_condition(), m.activity_waiting_for_condition());
  }
  const invocation = shellInvocation(segment.raw);
  if (!invocation) return null;
  const { name, args } = invocation;

  const written = redirectTarget(segment);
  if (written && ["cat", "echo", "printf", "tee"].includes(name) && (segment.heredoc !== undefined || name !== "cat" || args.length === 0)) {
    return writeStep(written, at, context);
  }
  if (name === "tee" && !segment.piped && segment.heredoc !== undefined) {
    const target = args.find((arg) => !arg.startsWith("-"));
    if (target) return writeStep(target, at, context);
  }
  if (name === "tee" && segment.piped) {
    const target = args.find((arg) => !arg.startsWith("-") && !arg.startsWith("/dev/"));
    return target ? { ...writeStep(target, at, context), rank: RANK.files } : null;
  }
  if (segment.piped && !/^xargs\b/.test(segment.code.trimStart()) && !["sh", "bash", "zsh", "sqlite3", "python", "python3"].includes(name)) return null;
  if (segment.piped && (name === "python" || name === "python3") && !args.some((arg) => arg.endsWith(".py"))) return null;
  if (NOISE.has(name)) {
    if (name === "sleep" && context.segments.every((other) => other === segment || NOISE.has(shellInvocation(other.raw)?.name ?? ":"))) {
      const seconds = durationSeconds(args[0]);
      return seconds === null
        ? plain("command", "hourglass", RANK.wait, m.activity_waited_for_condition(), m.activity_waiting_for_condition())
        : plain("command", "hourglass", RANK.wait, m.activity_waited({ duration: fmtDuration(seconds * 1000) }), m.activity_waiting_for({ duration: fmtDuration(seconds * 1000) }));
    }
    return null;
  }
  if (args.includes("--help") || (name !== "git" && name !== "jj" && args[0] === "help" && args.length <= 2)) {
    return { kind: "command", icon: "help", rank: RANK.info, phrase: phrases.help, targets: [{ name: [name, ...args.filter((arg) => !arg.startsWith("-") && arg !== "help")].slice(0, 3).join(" ") }] };
  }
  if (args.length === 1 && ["--version", "-V", "version"].includes(args[0]) && name !== "orx") {
    return plain("command", "info", RANK.info, m.activity_checked_version({ target: ltr(name) }), m.activity_checking_version({ target: ltr(name) }));
  }

  return readStep(invocation, segment, at, context)
    ?? editStep(invocation, segment, at, context)
    ?? searchStep(invocation, at, context)
    ?? vcsStep(invocation, segment, at, context)
    ?? githubStep(invocation)
    ?? devStep(invocation)
    ?? scriptStep(invocation, segment, at, context)
    ?? systemStep(invocation, at, context)
    ?? (segment.nested ? null : unknownStep(segment));
}

function unknownStep(segment: ShellSegment): Step {
  const raw = segment.raw
    .replace(/[\t\r ]+/g, " ")
    .replace(/^(?:(?:do|then|else|if|while|until|!|time)\s+)+/, "")
    .replace(/\s+(?:\d|&)?>>?\s*(?:&\d|\/dev\/null)/g, "")
    .trim();
  const command = raw.length > 160 ? `${raw.slice(0, 159)}…` : raw;
  return { kind: "command", icon: "terminal", rank: RANK.command, phrase: phrases.ran, targets: [{ name: command }] };
}

const INLINE_LANGUAGE: Record<string, string> = {
  python: "Python", python3: "Python", node: "Node.js", deno: "Deno", bun: "Bun", ruby: "Ruby", perl: "Perl",
  bash: "Bash", sh: "shell", zsh: "zsh", swift: "Swift",
};

const INTERPRETER_VALUES: Record<string, Set<string>> = {
  python: new Set(["-X", "-W", "-Q"]),
  node: new Set(["--import", "--require", "-r", "--loader", "--experimental-loader", "--env-file", "-C", "--conditions"]),
  ruby: new Set(["-I", "-r", "-C"]),
  perl: new Set(["-I", "-M", "-m"]),
};

function scriptStep(invocation: ShellInvocation, segment: ShellSegment, at: number, context: StepContext): Step | null {
  const { name, path, args } = invocation;
  const interpreter = /^python[\d.]*$/.test(name) ? "python" : name;
  const language = INLINE_LANGUAGE[interpreter];
  const ran = (file: string): Step => {
    const target = fileTarget(file, at, context);
    return { kind: "command", icon: "play", rank: RANK.script, phrase: phrases.ran, targets: [target], runs: target.file?.path };
  };

  if (language) {
    const inline = args.findIndex((arg) => arg === "-c" || arg === "-e" || arg === "--eval" || arg === "-");
    const valued = INTERPRETER_VALUES[interpreter] ?? new Set<string>();
    const positional = args.some((arg, index) => !arg.startsWith("-") && !valued.has(args[index - 1]));
    const code = inline >= 0
      ? args[inline] === "-" ? segment.heredoc : args[inline + 1]
      : segment.heredoc !== undefined && !positional ? segment.heredoc : undefined;
    if (code !== undefined) {
      if ((interpreter === "bash" || interpreter === "sh" || interpreter === "zsh") && args[inline] === "-c") {
        const inner = shellSteps(code, [], null);
        if (inner.length > 0) return inner.reduce((best, step) => step.rank > best.rank ? step : best);
      }
      if (interpreter === "python") {
        const written = pythonWrites(code).map((file) => fileTarget(file, at, context));
        if (written.length > 0) return { kind: "edit", icon: "file-pen", rank: RANK.edit, phrase: phrases.edited, targets: written };
      }
      return plain("command", "code", RANK.script, m.activity_ran_inline_script({ language }), m.activity_running_inline_script({ language }));
    }
    if (interpreter === "python" && args.includes("-m")) {
      const module = args[args.indexOf("-m") + 1];
      if (!module || ["http.server", "json.tool", "venv", "pip"].includes(module)) return null;
      return { kind: "command", icon: "play", rank: RANK.script, phrase: phrases.ran, targets: [{ name: module }] };
    }
    const file = args.find((arg, index) => !arg.startsWith("-") && !valued.has(args[index - 1]));
    if (file && fileLike(file)) return ran(file);
    return null;
  }
  if (["tsx", "ts-node", "deno"].includes(name)) {
    const file = args.find((arg) => !arg.startsWith("-") && arg !== "run");
    return file && fileLike(file) ? ran(file) : null;
  }
  if (path.includes("/") && fileLike(path) && !path.startsWith("/usr/") && !path.startsWith("/bin/") && !path.startsWith("/opt/homebrew/")) {
    return ran(path);
  }
  return null;
}

function pythonWrites(code: string): string[] {
  const literal = String.raw`(?:"([^"\n]+)"|'([^'\n]+)')`;
  const text = (match: RegExpMatchArray, group: number) => match[group] ?? match[group + 1];
  const values = new Map<string, string[]>();
  const hold = (name: string, held: string[]) => {
    const known = values.get(name);
    if (known) known.push(...held);
    else values.set(name, [...held]);
  };
  for (const match of code.matchAll(new RegExp(String.raw`(?:^|[\s;(])([A-Za-z_]\w*)\s*=\s*(?:(?:pathlib\.)?Path\(\s*)?${literal}`, "gm"))) {
    hold(match[1], [text(match, 2)]);
  }
  for (const match of code.matchAll(/\bfor\s+([A-Za-z_]\w*)\s+in\s+[[(]([^\])]*)[\])]/g)) {
    hold(match[1], [...match[2].matchAll(new RegExp(literal, "g"))].map((value) => text(value, 1)));
  }
  const calls = new Map<string, string[]>();
  for (const call of code.matchAll(new RegExp(String.raw`\b([A-Za-z_]\w*)\(\s*${literal}`, "g"))) {
    const known = calls.get(call[1]);
    if (known) known.push(text(call, 2));
    else calls.set(call[1], [text(call, 2)]);
  }
  for (const match of code.matchAll(/\bdef\s+([A-Za-z_]\w*)\s*\(\s*([A-Za-z_]\w*)/g)) hold(match[2], calls.get(match[1]) ?? []);

  const writtenTo = new Set<string>();
  const written = (expression: string) => writtenTo.add(expression);
  const expression = String.raw`((?:"[^"\n]+")|(?:'[^'\n]+')|[A-Za-z_]\w*)`;
  for (const match of code.matchAll(new RegExp(String.raw`\bopen\(\s*${expression}\s*,\s*(?:mode\s*=\s*)?["'][wax]`, "g"))) written(match[1]);
  for (const match of code.matchAll(new RegExp(String.raw`(?:pathlib\.)?Path\(\s*${expression}\s*\)\s*\.write_(?:text|bytes)\(`, "g"))) written(match[1]);
  for (const match of code.matchAll(/\b([A-Za-z_]\w*)\.write_(?:text|bytes)\(/g)) written(match[1]);

  const files = new Set<string>();
  for (const expression of writtenTo) {
    const quoted = new RegExp(`^${literal}$`).exec(expression);
    for (const file of quoted ? [text(quoted, 1)] : values.get(expression) ?? []) {
      if (/^[\w.~/@+-]+$/.test(file) && (/\.[A-Za-z0-9]+$/.test(file) || file.includes("/"))) files.add(file);
    }
  }
  return [...files];
}

function durationSeconds(value: string | undefined): number | null {
  const match = /^(\d+(?:\.\d+)?)([smhd]?)$/.exec(value ?? "");
  if (!match) return null;
  const unit = { "": 1, s: 1, m: 60, h: 3600, d: 86_400 }[match[2]] ?? 1;
  return Number(match[1]) * unit;
}

export function summarizeSteps(input: Step[]): ShellSummary | null {
  const runs = new Set(input.flatMap((step) => step.runs ? [step.runs] : []));
  const ran = new Set(input.flatMap((step) => step.writes && runs.has(step.writes) ? [step.writes] : []));
  const steps = mergeSteps(input.flatMap((step): Step[] => {
    if (step.writes && ran.has(step.writes)) return [];
    if (step.runs && ran.has(step.runs)) return [{ ...step, rank: RANK.script, phrase: phrases.wroteAndRan }];
    return [step];
  }));

  const described = steps.map((step) => ({ step, ...describe(step) }));
  const unique = described.filter((entry, index) => described.findIndex((other) => other.label === entry.label) === index);
  if (unique.length === 0) return null;
  const headline = unique.reduce((best, entry) => entry.step.rank > best.step.rank ? entry : best);
  return {
    kind: headline.step.kind,
    icon: headline.step.icon,
    label: headline.label,
    progress: headline.progress,
    files: (headline.step.targets ?? []).flatMap((target) => target.file ? [target.file] : []),
    more: unique.filter((entry) => entry !== headline).map((entry) => entry.label),
  };
}

function mergeSteps(steps: Step[]): Step[] {
  const merged: Step[] = [];
  for (const step of steps) {
    const { phrase, targets } = step;
    const same = phrase && targets && merged.find((other) => other.phrase === phrase);
    if (!same) {
      merged.push(step);
      continue;
    }
    const key = (target: Target) => target.file ? `${target.file.path}@${target.file.ref ?? ""}` : target.name;
    const known = new Set(same.targets?.map(key));
    same.targets = [...same.targets ?? [], ...targets.filter((target) => !known.has(key(target)))];
  }
  return merged;
}

function describe(step: Step): { label: string; progress: string } {
  if (step.phrase && step.targets?.length) {
    const target = listNames(step.targets.map((value) => ltr(value.name)));
    return { label: step.phrase.done(target), progress: step.phrase.doing(target) };
  }
  return { label: step.label ?? "", progress: step.progress ?? step.label ?? "" };
}
