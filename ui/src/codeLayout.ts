// Preflight isn't imported (see tailwind.css), so the UA's
// `pre, code { font-family: monospace }` beats an inherited font — every code
// element needs these spelled out rather than relying on an ancestor.
export const CODE_TEXT_CLASS_NAME = "code-source-text";

export const CODE_WRAP_CLASS_NAME = "code-source-wrap";

export const CODE_GUTTER_CLASS_NAME = "file-view-gutter text-right text-muted select-none";

export function codeGutter(lineCount: number): { ruleCh: number; codeCh: number } {
  const ruleCh = String(lineCount).length + 2;
  return { ruleCh, codeCh: ruleCh + 2 };
}
