import { useEffect, useSyncExternalStore, type ReactNode } from "react";
import { refractor } from "refractor/core";
import type { Syntax } from "refractor/core";

export { refractor };

type GrammarLoader = () => Promise<{ default: Syntax }>;

const GRAMMAR_ALIASES: Record<string, string> = {
  bat: "batch",
  cc: "cpp",
  cmd: "batch",
  cs: "csharp",
  cxx: "cpp",
  dockerfile: "docker",
  gql: "graphql",
  h: "c",
  hh: "cpp",
  hpp: "cpp",
  hs: "haskell",
  htm: "markup",
  html: "markup",
  jl: "julia",
  js: "javascript",
  kt: "kotlin",
  m: "matlab",
  md: "markdown",
  mk: "makefile",
  ml: "ocaml",
  pl: "perl",
  proto: "protobuf",
  ps1: "powershell",
  py: "python",
  rb: "ruby",
  rs: "rust",
  sh: "bash",
  shell: "bash",
  svg: "markup",
  tex: "latex",
  tf: "hcl",
  ts: "typescript",
  xml: "markup",
  yml: "yaml",
  zsh: "bash",
};

const GRAMMAR_LOADERS: Partial<Record<string, GrammarLoader>> = {
  bash: () => import("refractor/bash"),
  batch: () => import("refractor/batch"),
  c: () => import("refractor/c"),
  clike: () => import("refractor/clike"),
  cmake: () => import("refractor/cmake"),
  cpp: () => import("refractor/cpp"),
  csharp: () => import("refractor/csharp"),
  css: () => import("refractor/css"),
  csv: () => import("refractor/csv"),
  diff: () => import("refractor/diff"),
  docker: () => import("refractor/docker"),
  glsl: () => import("refractor/glsl"),
  go: () => import("refractor/go"),
  graphql: () => import("refractor/graphql"),
  haskell: () => import("refractor/haskell"),
  hcl: () => import("refractor/hcl"),
  ini: () => import("refractor/ini"),
  java: () => import("refractor/java"),
  javascript: () => import("refractor/javascript"),
  json: () => import("refractor/json"),
  jsx: () => import("refractor/jsx"),
  julia: () => import("refractor/julia"),
  kotlin: () => import("refractor/kotlin"),
  latex: () => import("refractor/latex"),
  lua: () => import("refractor/lua"),
  makefile: () => import("refractor/makefile"),
  markdown: () => import("refractor/markdown"),
  markup: () => import("refractor/markup"),
  matlab: () => import("refractor/matlab"),
  nginx: () => import("refractor/nginx"),
  nix: () => import("refractor/nix"),
  ocaml: () => import("refractor/ocaml"),
  perl: () => import("refractor/perl"),
  php: () => import("refractor/php"),
  powershell: () => import("refractor/powershell"),
  protobuf: () => import("refractor/protobuf"),
  python: () => import("refractor/python"),
  r: () => import("refractor/r"),
  regex: () => import("refractor/regex"),
  ruby: () => import("refractor/ruby"),
  rust: () => import("refractor/rust"),
  scala: () => import("refractor/scala"),
  scss: () => import("refractor/scss"),
  sql: () => import("refractor/sql"),
  swift: () => import("refractor/swift"),
  toml: () => import("refractor/toml"),
  tsx: () => import("refractor/tsx"),
  typescript: () => import("refractor/typescript"),
  vim: () => import("refractor/vim"),
  wasm: () => import("refractor/wasm"),
  yaml: () => import("refractor/yaml"),
  zig: () => import("refractor/zig"),
};

const inFlight = new Map<string, Promise<boolean>>();
const listeners = new Set<() => void>();
let grammarVersion = 0;

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

function getGrammarVersion() {
  return grammarVersion;
}

function canonicalLanguage(lang: string | null | undefined): string | null {
  if (!lang) return null;
  const normalized = lang.trim().toLowerCase();
  if (!normalized) return null;
  return GRAMMAR_ALIASES[normalized] ?? normalized;
}

export function ensureSyntaxLanguage(lang: string | null | undefined): Promise<boolean> {
  const key = canonicalLanguage(lang);
  if (!key) return Promise.resolve(false);
  if (refractor.registered(key)) return Promise.resolve(true);
  const existing = inFlight.get(key);
  if (existing) return existing;
  const loader = GRAMMAR_LOADERS[key];
  if (!loader) return Promise.resolve(false);
  const promise = loader()
    .then((mod) => {
      if (!refractor.registered(key)) {
        refractor.register(mod.default);
        grammarVersion += 1;
        for (const listener of listeners) listener();
      }
      return true;
    })
    .catch(() => false)
    .finally(() => {
      inFlight.delete(key);
    });
  inFlight.set(key, promise);
  return promise;
}

export function useSyntaxLanguage(lang: string | null | undefined): boolean {
  const key = canonicalLanguage(lang);
  useSyncExternalStore(subscribe, getGrammarVersion);
  const ready = key !== null && refractor.registered(key);
  useEffect(() => {
    if (key && !ready) void ensureSyntaxLanguage(key);
  }, [key, ready]);
  return ready;
}

interface HastNode {
  type: string;
  value?: string;
  properties?: { className?: string[] };
  children?: HastNode[];
}

function tokenize(code: string, lang: string | null, maxBytes: number): HastNode[] | null {
  const key = canonicalLanguage(lang);
  if (!key || !refractor.registered(key) || code.length > maxBytes) return null;
  try {
    return refractor.highlight(code, key).children as HastNode[];
  } catch {
    return null;
  }
}

function hastToReact(node: HastNode, key: number): ReactNode {
  if (node.type === "text") return node.value ?? "";
  if (node.type !== "element") return null;
  return (
    <span key={key} className={(node.properties?.className ?? []).join(" ")}>
      {(node.children ?? []).map(hastToReact)}
    </span>
  );
}

export function highlight(code: string, lang: string | null, maxBytes = 300_000): ReactNode {
  return tokenize(code, lang, maxBytes)?.map(hastToReact) ?? code;
}

export function highlightLines(code: string, lang: string | null, maxBytes = 300_000): ReactNode[] {
  const tokens = tokenize(code, lang, maxBytes);
  if (!tokens) return code.split("\n");
  const lines: ReactNode[][] = [];
  let line: ReactNode[] = [];
  const open: string[] = [];
  let key = 0;
  const emit = (text: string) => {
    let node: ReactNode = text;
    for (let i = open.length - 1; i >= 0; i--) {
      node = <span key={key++} className={open[i]}>{node}</span>;
    }
    line.push(node);
  };
  const walk = (node: HastNode) => {
    if (node.type === "text") {
      (node.value ?? "").split("\n").forEach((part, i) => {
        if (i > 0) {
          lines.push(line);
          line = [];
        }
        if (part) emit(part);
      });
      return;
    }
    if (node.type !== "element") return;
    open.push((node.properties?.className ?? []).join(" "));
    (node.children ?? []).forEach(walk);
    open.pop();
  };
  tokens.forEach(walk);
  lines.push(line);
  return lines;
}

export function isBlankLine(line: ReactNode): boolean {
  return Array.isArray(line) ? line.length === 0 : line === "";
}
