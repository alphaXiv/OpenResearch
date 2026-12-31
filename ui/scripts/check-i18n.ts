import { readFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const uiDir = dirname(dirname(fileURLToPath(import.meta.url)));
const settings = await readSettings(join(uiDir, "project.inlang/settings.json"));
const catalogs = new Map<string, Record<string, unknown>>();
const errors: string[] = [];

for (const locale of settings.locales) {
  const file = join(uiDir, "messages", `${locale}.json`);
  try {
    catalogs.set(locale, await readObject(file));
  } catch (error) {
    errors.push(`${locale}: ${error instanceof Error ? error.message : String(error)}`);
  }
}

const base = catalogs.get(settings.baseLocale);
if (!base) {
  errors.push(`Base locale catalog is unavailable: ${settings.baseLocale}`);
} else {
  const baseKeys = messageKeys(base);
  for (const [locale, catalog] of catalogs) {
    const keys = messageKeys(catalog);
    const missing = baseKeys.filter((key) => !keys.includes(key));
    const unexpected = keys.filter((key) => !baseKeys.includes(key));
    const invalid = keys.filter((key) => {
      const message = catalog[key];
      return typeof message !== "string" || message.trim() === "";
    });
    const placeholderMismatch = keys.filter((key) => {
      const message = catalog[key];
      return typeof message === "string" && placeholders(message).join(",") !== placeholders(base[key]).join(",");
    });
    const entities = keys.filter((key) => {
      const message = catalog[key];
      return typeof message === "string" && /&(?:apos|quot|amp|lt|gt);/.test(message);
    });
    if (missing.length) errors.push(`${locale}: missing keys: ${missing.join(", ")}`);
    if (unexpected.length) errors.push(`${locale}: unexpected keys: ${unexpected.join(", ")}`);
    if (invalid.length) errors.push(`${locale}: empty or non-string values: ${invalid.join(", ")}`);
    if (placeholderMismatch.length) errors.push(`${locale}: placeholder mismatch: ${placeholderMismatch.join(", ")}`);
    if (entities.length) errors.push(`${locale}: HTML entities must be decoded: ${entities.join(", ")}`);
  }
}

if (errors.length) {
  console.error(`Localization catalog lint failed:\n${errors.map((error) => `- ${error}`).join("\n")}`);
  process.exitCode = 1;
}

function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function isStringList(value: unknown): value is string[] {
  return Array.isArray(value) && value.every((item: unknown) => typeof item === "string");
}

async function readObject(file: string) {
  try {
    const value: unknown = JSON.parse(await readFile(file, "utf8"));
    if (!isObject(value)) throw new Error("expected a JSON object");
    return value;
  } catch (error) {
    throw new Error(`${file}: ${error instanceof Error ? error.message : String(error)}`);
  }
}

async function readSettings(file: string) {
  const { baseLocale, locales } = await readObject(file);
  if (typeof baseLocale !== "string" || !isStringList(locales)) {
    throw new Error(`${file}: expected a baseLocale and a list of locales`);
  }
  return { baseLocale, locales };
}

function messageKeys(catalog: Record<string, unknown>) {
  return Object.keys(catalog)
    .filter((key) => !key.startsWith("$"))
    .sort();
}

function placeholders(message: unknown) {
  if (typeof message !== "string") return [];
  return [...message.matchAll(/\{([A-Za-z][A-Za-z0-9_]*)\}/g)]
    .map((match) => match[1])
    .sort();
}
