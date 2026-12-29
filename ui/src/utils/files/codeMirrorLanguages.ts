import type { LanguageDescription } from "@codemirror/language";

const FENCED_CODE_BLOCK = /^\s*(?:```|~~~)/m;

let cachedLanguages: readonly LanguageDescription[] | null = null;
let loadPromise: Promise<readonly LanguageDescription[]> | null = null;

export function hasFencedCodeBlock(text: string): boolean {
  return FENCED_CODE_BLOCK.test(text);
}

export function getLoadedCodeLanguages(): readonly LanguageDescription[] | null {
  return cachedLanguages;
}

export function loadCodeLanguages(): Promise<readonly LanguageDescription[]> {
  if (cachedLanguages) return Promise.resolve(cachedLanguages);
  loadPromise ??= import("@codemirror/language-data").then(
    (mod) => {
      cachedLanguages = mod.languages;
      return mod.languages;
    },
    (error: unknown) => {
      loadPromise = null;
      throw error;
    },
  );
  return loadPromise;
}
