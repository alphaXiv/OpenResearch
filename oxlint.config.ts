import { defineConfig } from "oxlint";

// alphaxiv.org's rules, minus its local JS-plugin rules, overrides and app-specific import bans.
export default defineConfig({
  $schema: "./node_modules/oxlint/configuration_schema.json",
  options: { typeAware: true },
  ignorePatterns: ["**/node_modules/**", "**/dist/**", "ui/src/paraglide/**", "**/*.gen.ts"],
  env: {
    browser: true,
    es6: true,
    node: true,
    vitest: true,
  },
  plugins: ["typescript", "oxc", "import", "vitest", "react"],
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
    "no-underscore-dangle": "off",
    "no-eval": "error",
    "no-new-func": "error",
    "no-useless-constructor": "error",
    "no-new-wrappers": "error",
    "no-unassigned-vars": "error",
    "no-undef": "off",
    "no-redeclare": "off",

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
    "typescript/consistent-return": "off",
    "typescript/dot-notation": "off", // incorrectly implemented
    "typescript/no-base-to-string": ["error", { ignoredTypeNames: ["Error", "RegExp", "URL", "URLSearchParams"] }],
    // allow `.catch((err) => console.error(...))`
    "typescript/no-confusing-void-expression": ["error", { ignoreArrowShorthand: true }],
    // not sure how to make allowlist our own code but deny thirdparty packages
    "typescript/no-deprecated": "off",
    "typescript/no-empty-object-type": "error",
    "typescript/no-explicit-any": "error",
    "typescript/no-floating-promises": "error",
    "typescript/no-for-in-array": "error",
    "typescript/no-implied-eval": "error",
    "typescript/no-import-type-side-effects": "error",
    // `void` can be used in a valid way for more than return types
    "typescript/no-invalid-void-type": "off",
    "typescript/no-meaningless-void-operator": "error",
    "typescript/no-misused-promises": "error",
    // non-null assertions are useful
    "typescript/no-non-null-assertion": "off",
    "typescript/no-redundant-type-constituents": "off", // unhelpful
    "typescript/no-this-alias": "error",
    "typescript/no-unnecessary-type-conversion": "off",
    "typescript/no-unnecessary-boolean-literal-compare": "error",
    // this rule is legendary but it bans `while (true)` by default
    "typescript/no-unnecessary-condition": [
      "error",
      { allowConstantLoopConditions: "only-allowed-literals", checkTypePredicates: true },
    ],
    "typescript/no-unnecessary-template-expression": "error",
    "typescript/no-unnecessary-type-assertion": "error",
    // this breaks stuff for places like branded strings and some return types, i havent seen it flag a correct flag from it.
    "typescript/no-unnecessary-type-parameters": "off",
    "typescript/no-unsafe-argument": "error",
    "typescript/no-unsafe-assignment": "error",
    "typescript/no-unsafe-call": "error",
    "typescript/no-unsafe-enum-comparison": "error",
    "typescript/no-unsafe-member-access": "error",
    "typescript/no-unsafe-return": "error",
    "typescript/no-unsafe-type-assertion": "off",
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
    "typescript/prefer-includes": "off",
    "typescript/prefer-optional-chain": "off",
    "typescript/prefer-promise-reject-errors": "error",
    "typescript/prefer-reduce-type-parameter": "error",
    "typescript/prefer-regexp-exec": "off",
    "typescript/prefer-return-this-type": "error",
    "typescript/prefer-string-starts-ends-with": "off",
    "typescript/require-array-sort-compare": "off",
    "typescript/require-await": "error",
    "typescript/restrict-template-expressions": "off",
    "typescript/restrict-plus-operands": "error",
    "typescript/unbound-method": "error",

    "vitest/no-disabled-tests": "error",
    "vitest/expect-expect": "off",
    "vitest/no-commented-out-tests": "off",
    "vitest/no-conditional-expect": "off",
    "vitest/no-focused-tests": "error",
    "vitest/no-identical-title": "error",
    "vitest/no-standalone-expect": "off",
    "vitest/prefer-to-have-length": "error",
    "vitest/prefer-snapshot-hint": "off",
    "vitest/require-mock-type-parameters": "off",
    "vitest/require-to-throw-message": "off",
    "vitest/valid-describe-callback": "off",
    "vitest/valid-expect": "off",
    "vitest/valid-expect-in-promise": "off",
    "vitest/valid-title": "off",

    "react/exhaustive-deps": "error",
    "react/jsx-key": "error",
    "react/jsx-no-comment-textnodes": "error",
    "react/jsx-no-duplicate-props": "error",
    "react/jsx-no-undef": "error",
    // tsc provides these
    "react/no-unknown-property": "off",
    // Automatic runtime is always used
    "react/react-in-jsx-scope": "off",
    // Unambiguous syntax
    "react/no-unescaped-entities": "off",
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
      files: [
        "ui/src/api.ts",
        "ui/src/eventSocket.ts",
        "ui/src/queries/client.ts",
        "ui/src/components/AccountChip.tsx",
        "ui/src/components/AcpAuthDialog.tsx",
        "ui/src/components/HarnessSetupDialog.tsx",
        "ui/src/components/Onboarding.tsx",
        "ui/src/components/ProjectTerminal.tsx",
        "ui/src/components/SettingsPage.tsx",
        "ui/src/components/SshConnectTerminal.tsx",
      ],
      rules: {
        "orx/no-raw-api-paths": "off",
      },
    },
    {
      files: ["e2e/**"],
      rules: {
        "orx/no-ad-hoc-screenshots": "error",
        "orx/no-forced-actions": "error",
        "orx/no-mkfifo": "error",
        "orx/no-mocked-responses": "error",
        "orx/no-networkidle": "error",
        "orx/no-serial-mode": "error",
        "orx/no-sleep": "error",
        "orx/no-to-pass": "error",
        "orx/no-unconditional-skip": "error",

        "no-console": "off",
        "no-empty-pattern": "off",
        "no-unused-vars": "off",
        "prefer-destructuring": "off",
        "prefer-template": "off",
        "react/rules-of-hooks": "off",
        "typescript/no-confusing-void-expression": "off",
        "typescript/no-explicit-any": "off",
        "typescript/no-misused-promises": "off",
        "typescript/no-misused-spread": "off",
        "typescript/no-unnecessary-condition": "off",
        "typescript/no-unnecessary-type-assertion": "off",
        "typescript/no-unsafe-argument": "off",
        "typescript/no-unsafe-assignment": "off",
        "typescript/no-unsafe-call": "off",
        "typescript/no-unsafe-member-access": "off",
        "typescript/no-unsafe-return": "off",
        "typescript/prefer-promise-reject-errors": "off",
        "typescript/require-await": "off",
        "typescript/restrict-plus-operands": "off",
      },
    },
  ],
});
