import { defineConfig } from "oxlint";

// alphaxiv.org's rules, minus its local JS-plugin rules, overrides and app-specific import bans.
const componentValues = { group: ["**/components/**"], allowTypeImports: true };

export default defineConfig({
  $schema: "./node_modules/oxlint/configuration_schema.json",
  options: { typeAware: true },
  ignorePatterns: ["**/node_modules/**", "**/dist/**", "ui/src/paraglide/**", "**/*.gen.ts"],
  env: {
    browser: true,
    es6: true,
    node: true,
  },
  plugins: ["typescript", "oxc", "import", "react"],
  jsPlugins: ["./scripts/oxlint-rules.ts"],
  categories: {
    correctness: "error",
  },
  rules: {
    // Prevent debugging tools escaping into production
    "no-console": ["error", { allow: ["warn", "error", "info", "debug", "table"] }],
    "no-debugger": "error",

    // JS best practices
    "prefer-const": ["error", { destructuring: "all" }],
    "object-shorthand": "error",
    "prefer-destructuring": [
      "error",
      {
        VariableDeclarator: { array: false, object: true },
        AssignmentExpression: { array: false, object: false },
      },
    ],
    "prefer-template": "error",
    "prefer-rest-params": "error",
    "prefer-spread": "error",
    "prefer-arrow-callback": "error",
    "no-var": "error",
    "no-underscore-dangle": "error",
    "no-eval": "error",
    "no-new-func": "error",
    "no-useless-constructor": "error",
    "no-new-wrappers": "error",
    "no-unassigned-vars": "error",
    "no-undef": "error",
    "no-redeclare": "error",

    "no-unused-vars": [
      "error",
      {
        args: "all",
        argsIgnorePattern: "^_",
        caughtErrors: "all",
        destructuredArrayIgnorePattern: "^_",
        varsIgnorePattern: "^_",
        ignoreRestSiblings: true,
      },
    ],
    "typescript/await-thenable": "error",
    // reduce comment length to one character because one shouldn't game the system
    "typescript/ban-ts-comment": ["error", { minimumDescriptionLength: 1 }],
    "typescript/consistent-type-imports": [
      "error",
      {
        disallowTypeAnnotations: false,
        fixStyle: "inline-type-imports",
        prefer: "type-imports",
      },
    ],
    "typescript/consistent-return": "error",
    "typescript/dot-notation": "error",
    "typescript/no-base-to-string": ["error", { ignoredTypeNames: ["Error", "RegExp", "URL", "URLSearchParams"] }],
    // allow `.catch((err) => console.error(...))`
    "typescript/no-confusing-void-expression": ["error", { ignoreArrowShorthand: true }],
    "typescript/no-deprecated": ["error", { allow: [{ from: "lib", name: ["execCommand", "keyCode"] }] }],
    "typescript/no-empty-object-type": "error",
    "typescript/no-explicit-any": "error",
    "typescript/no-floating-promises": "error",
    "typescript/no-for-in-array": "error",
    "typescript/no-implied-eval": "error",
    "typescript/no-import-type-side-effects": "error",
    "typescript/no-invalid-void-type": "error",
    "typescript/no-meaningless-void-operator": "error",
    "typescript/no-misused-promises": "error",
    "typescript/no-non-null-assertion": "error",
    "typescript/no-redundant-type-constituents": "error",
    "typescript/no-this-alias": "error",
    "typescript/no-unnecessary-type-conversion": "error",
    "typescript/no-unnecessary-boolean-literal-compare": "error",
    // this rule is legendary but it bans `while (true)` by default
    "typescript/no-unnecessary-condition": [
      "error",
      { allowConstantLoopConditions: "only-allowed-literals", checkTypePredicates: true },
    ],
    "typescript/no-unnecessary-template-expression": "error",
    "typescript/no-unnecessary-type-assertion": "error",
    "typescript/no-unnecessary-type-parameters": "error",
    "typescript/no-unsafe-argument": "error",
    "typescript/no-unsafe-assignment": "error",
    "typescript/no-unsafe-call": "error",
    "typescript/no-unsafe-enum-comparison": "error",
    "typescript/no-unsafe-member-access": "error",
    "typescript/no-unsafe-return": "error",
    "typescript/no-unsafe-type-assertion": "error",
    "typescript/no-unsafe-unary-minus": "error",
    // TanStack Router's `notFound()` and `redirect()` return plain control-flow
    // objects that are meant to be thrown. The rule only honors structured type
    // specifiers, not bare type names, so each must name its declaring package.
    "typescript/only-throw-error": [
      "error",
      {
        allow: [
          { from: "package", name: "NotFoundError", package: "@tanstack/router-core" },
          { from: "package", name: "Redirect", package: "@tanstack/router-core" },
        ],
        allowRethrowing: true,
      },
    ],
    "typescript/prefer-includes": "error",
    "typescript/prefer-optional-chain": "error",
    "typescript/prefer-promise-reject-errors": "error",
    "typescript/prefer-reduce-type-parameter": "error",
    "typescript/prefer-regexp-exec": "error",
    "typescript/prefer-return-this-type": "error",
    "typescript/prefer-string-starts-ends-with": "error",
    "typescript/require-array-sort-compare": "error",
    "typescript/require-await": "error",
    "typescript/restrict-template-expressions": "error",
    "typescript/restrict-plus-operands": "error",
    "typescript/unbound-method": "error",

    "react/exhaustive-deps": "error",
    "react/jsx-key": "error",
    "react/jsx-no-comment-textnodes": "error",
    "react/jsx-no-duplicate-props": "error",
    "react/jsx-no-undef": "error",
    "react/no-unknown-property": "error",
    "react/no-unescaped-entities": "error",
    "react/rules-of-hooks": "error",
  },
  overrides: [
    {
      files: ["ui/src/**"],
      rules: {
        "orx/no-raw-api-paths": "error",
        "orx/theme-tokens-only": "error",
      },
    },
    {
      files: ["ui/src/components/**"],
      rules: { "no-restricted-properties": ["error", { property: "listen" }] },
    },
    {
      files: ["ui/src/{api,hooks,mutations,queries,utils}/**"],
      rules: { "no-restricted-imports": ["error", { patterns: [componentValues] }] },
    },
    {
      files: ["ui/src/queries/**"],
      rules: {
        "no-restricted-imports": ["error", { patterns: [componentValues, { group: ["**/mutations/**", "@clo/react-mutation"] }] }],
        "no-restricted-properties": ["error", { object: "ws", property: "api" }],
      },
    },
    {
      files: ["e2e/**"],
      rules: {
        "orx/no-ad-hoc-screenshots": "error",
        "orx/no-forced-actions": "error",
        "orx/no-internal-checks": "error",
        "orx/no-mkfifo": "error",
        "orx/no-mocked-responses": "error",
        "orx/no-networkidle": "error",
        "orx/no-serial-mode": "error",
        "orx/no-sleep": "error",
        "orx/no-to-pass": "error",
        "orx/no-unconditional-skip": "error",
        "orx/require-on-screen-check": "error",
      },
    },
  ],
});
