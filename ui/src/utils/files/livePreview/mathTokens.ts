export interface MathToken {
  from: number;
  to: number;
  latex: string;
  block: boolean;
}

export function isEscaped(text: string, index: number): boolean {
  let slashes = 0;
  for (let cursor = index - 1; cursor >= 0 && text[cursor] === "\\"; cursor--) slashes++;
  return slashes % 2 === 1;
}

const CURRENCY_START = /^\d+(?:,\d{3})*(?:\.\d+)?/;

export function findMathTokens(text: string): MathToken[] {
  const tokens: MathToken[] = [];
  const n = text.length;
  let i = 0;
  while (i < n) {
    if (text[i] === "\\" && (text[i + 1] === "[" || text[i + 1] === "(") && !isEscaped(text, i)) {
      const closer = text[i + 1] === "[" ? "\\]" : "\\)";
      let close = text.indexOf(closer, i + 2);
      while (close !== -1 && isEscaped(text, close)) close = text.indexOf(closer, close + 1);
      if (close === -1) {
        i += 2;
        continue;
      }
      const latex = text.slice(i + 2, close).trim();
      let block = false;
      if (text[i + 1] === "[") {
        const lineStart = text.lastIndexOf("\n", i - 1) + 1;
        const lineEnd = text.indexOf("\n", close + 2);
        block = !text.slice(lineStart, i).trim() && !text.slice(close + 2, lineEnd === -1 ? n : lineEnd).trim();
      }
      if (latex) tokens.push({ from: i, to: close + 2, latex, block });
      i = close + 2;
      continue;
    }
    if (text[i] !== "$" || isEscaped(text, i)) {
      i++;
      continue;
    }
    if (text[i + 1] === "$") {
      let close = -1;
      for (let j = i + 2; j + 1 < n; j++) {
        if (text[j] === "$" && text[j + 1] === "$" && !isEscaped(text, j)) {
          close = j;
          break;
        }
      }
      if (close === -1) break;
      const latex = text.slice(i + 2, close).trim();
      const lineStart = text.lastIndexOf("\n", i - 1) + 1;
      const lineEnd = text.indexOf("\n", close + 2);
      const block = !text.slice(lineStart, i).trim() && !text.slice(close + 2, lineEnd === -1 ? n : lineEnd).trim();
      if (latex) tokens.push({ from: i, to: close + 2, latex, block });
      i = close + 2;
      continue;
    }
    if (i > 0 && /[A-Za-z0-9]/.test(text[i - 1])) {
      i++;
      continue;
    }
    const newline = text.indexOf("\n", i + 1);
    const lineEnd = newline === -1 ? n : newline;
    let close = -1;
    for (let j = i + 1; j < lineEnd; j++) {
      if (text[j] === "$" && !isEscaped(text, j)) {
        close = j;
        break;
      }
    }
    if (close === -1) {
      i++;
      continue;
    }
    const raw = text.slice(i + 1, close);
    const afterClose = text[close + 1] ?? "";
    if (/^\s|\s$/.test(raw) || /\d/.test(afterClose) || (CURRENCY_START.test(raw) && /[A-Za-z]/.test(afterClose))) {
      i++;
      continue;
    }
    const latex = raw.trim();
    if (latex) tokens.push({ from: i, to: close + 1, latex, block: false });
    i = close + 1;
  }
  return tokens;
}
