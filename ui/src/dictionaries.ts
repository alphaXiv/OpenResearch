import { getLocale, type Locale } from "./paraglide/runtime.js";

type Dictionary = typeof import("./paraglide/messages/en.js");
const files = import.meta.glob<Dictionary>(["./paraglide/messages/*.js", "!./paraglide/messages/_index.js"]);
const loaded = new Map<Locale, Dictionary>();

export async function loadDictionary(locale: Locale) {
  if (loaded.has(locale)) return;
  const module = await files[`./paraglide/messages/${locale}.js`]();
  loaded.set(locale, module);
}

export function dictionary(locale: Locale = getLocale()) {
  const words = loaded.get(locale);
  if (!words) throw new Error(`No dictionary loaded for ${locale}`);
  return words;
}
