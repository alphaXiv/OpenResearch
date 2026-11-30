// The `local` oxlint plugin: register each rule in scripts/oxlint-rules/ here, then turn it on in oxlint.config.ts.
import noEmptyCatchCallback from "./oxlint-rules/no-empty-catch-callback.ts";

export default {
  meta: { name: "local" },
  rules: {
    "no-empty-catch-callback": noEmptyCatchCallback,
  },
};
