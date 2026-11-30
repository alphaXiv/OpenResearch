import { defineConfig } from "oxlint";

// Only the rules listed here run: every category is off, so an oxlint upgrade adds nothing on its own.
export default defineConfig({
  $schema: "./node_modules/oxlint/configuration_schema.json",
  options: { typeAware: true },
  ignorePatterns: ["src/paraglide/**", "**/*.gen.ts"],
  plugins: ["typescript"],
  jsPlugins: [{ name: "local", specifier: "./scripts/oxlint-rules.ts" }],
  categories: { correctness: "off", suspicious: "off", pedantic: "off", perf: "off", style: "off", restriction: "off", nursery: "off" },
  rules: {
    // Nothing is lost silently (AGENTS.md, "Errors"): a promise is awaited, returned, handled, or `void`ed on purpose.
    "typescript/no-floating-promises": "error",
    // The same for a rejection handler that does nothing.
    "local/no-empty-catch-callback": "error",

    // Unknown is not absent (AGENTS.md, "Errors"): a value of unknown shape gets an interface and a type guard before
    // its fields are read, so a misspelled or renamed key fails the lint instead of reading as missing.
    "typescript/no-unsafe-assignment": "error",
    "typescript/no-unsafe-return": "error",
    "typescript/no-unsafe-type-assertion": "error",
    "local/no-typeof-literal-key": "error",
  },
});
