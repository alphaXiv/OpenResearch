import type { Glyph } from "@/components/chat/glyphs";
import { containsShellGlob } from "./orxCommand";
import { segmentFilePath } from "./shell";
import type { StepContext, Target } from "./step";

export const IMAGE_FILE = /\.(?:apng|avif|bmp|gif|heic|ico|jpe?g|png|svg|tiff?|webp)$/i;

export function baseName(path: string): string {
  const trimmed = path.replace(/[\\/]+$/, "");
  return trimmed.slice(Math.max(trimmed.lastIndexOf("/"), trimmed.lastIndexOf("\\")) + 1) || trimmed;
}

export function optionValue(args: string[], ...flags: string[]): string | undefined {
  const at = args.findIndex((arg) => flags.includes(arg));
  return at < 0 ? undefined : args[at + 1];
}

export function plainTarget(value: string | undefined): string | null {
  const target = value?.replace(/[)'"]+$/, "");
  if (!target || target === "-" || /^\d+$/.test(target) || /[$`]/.test(target) || containsShellGlob(target)) return null;
  return target;
}

export function fileLike(value: string | undefined): string | null {
  const target = plainTarget(value);
  if (!target) return null;
  const name = baseName(target);
  return target.includes("/") || target.startsWith(".") || /\.[A-Za-z0-9][A-Za-z0-9_-]*$/.test(name)
    || /^(?:Dockerfile|Makefile|README|LICENSE|NOTICE|CHANGELOG|Cargo\.lock)$/i.test(name)
    ? target
    : null;
}

export function fileTarget(target: string, at: number, context: StepContext, ref?: string): Target {
  const path = segmentFilePath(target, context.segments, at, context.workdir);
  return path ? { name: baseName(target), file: { name: baseName(target), path, ...(ref ? { ref } : {}) } } : { name: baseName(target) };
}

export function fileGlyph(name: string): Glyph {
  if (IMAGE_FILE.test(name)) return "image";
  if (/\.(?:md|markdown|mdx|txt|rst|tex|log|out|err|pdf)$/i.test(name)) return "file-text";
  if (/\.(?:json|jsonl|ya?ml|toml|ini|cfg|conf|lock)$/i.test(name)) return "file-braces";
  if (/\.(?:csv|tsv|xlsx?|parquet)$/i.test(name)) return "file-spreadsheet";
  return "file-code";
}

export function withoutVariables(value: string): string {
  return value.replace(/\$\{?[A-Za-z_][A-Za-z0-9_]*\}?/g, "*");
}

export function looseTarget(value: string, at: number, context: StepContext): Target | null {
  if (!value || value.startsWith("-") || /^\d+$/.test(value)) return null;
  const plainPath = plainTarget(value);
  if (plainPath) return fileTarget(plainPath, at, context);
  const segments = withoutVariables(value).replace(/[\\/]+$/, "").split(/[\\/]/);
  const last = segments.at(-1) ?? value;
  const name = /[*?[\]{}$]/.test(last) || segments.length < 2 ? last : segments.slice(-2).join("/");
  return { name };
}
