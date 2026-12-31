import { m } from "@/paraglide/messages.js";
import type { ShellInvocation } from "./shell";
import { phrases, plain, RANK, type Step } from "./step";

export function devStep(invocation: ShellInvocation): Step | null {
  const { name, args } = invocation;
  const tests = () => plain("command", "tests", RANK.test, m.chat_panel_ran_tests(), m.activity_running_tests());
  const types = () => plain("command", "types", RANK.check, m.chat_panel_checked_types(), m.activity_checking_types());
  const lint = () => plain("command", "lint", RANK.check, m.chat_panel_checked_code_style(), m.activity_checking_code_style());
  const format = () => plain("command", "format", RANK.format, m.activity_formatted_code(), m.activity_formatting_code());
  const build = () => plain("command", "build", RANK.build, m.chat_panel_built_the_project(), m.activity_building_the_project());
  const install = (packages: string[] = []): Step => {
    const names = packages.filter((arg) => !arg.startsWith("-") && !/[/\\]/.test(arg));
    return names.length > 0
      ? { kind: "command", icon: "package", rank: RANK.install, phrase: phrases.installed, targets: names.map((value) => ({ name: value })) }
      : plain("command", "package", RANK.install, m.activity_installed_dependencies(), m.activity_installing_dependencies());
  };
  const script = (value: string | undefined): Step | null => {
    const base = value?.split(":")[0];
    if (base === "test" || base === "e2e" || base === "spec") return tests();
    if (base === "typecheck" || base === "check-types" || base === "tsc") return types();
    if (base === "lint") return lint();
    if (base === "format" || base === "fmt") return format();
    if (base === "build") return build();
    return null;
  };

  switch (name) {
    case "cargo": {
      const sub = args.find((arg) => !arg.startsWith("-") && !arg.startsWith("+"));
      if (sub === "test" || sub === "nextest" || sub === "t") return tests();
      if (sub === "check" || sub === "c") return types();
      if (sub === "clippy") return lint();
      if (sub === "fmt") return args.includes("--check") ? lint() : format();
      if (sub === "build" || sub === "b") return build();
      if (sub === "add" || sub === "install") return install(args.slice(args.indexOf(sub) + 1));
      if (sub === "clean") return plain("command", "trash", RANK.files, m.activity_cleaned_build(), m.activity_cleaning_build());
      return null;
    }
    case "pnpm":
    case "npm":
    case "yarn":
    case "bun": {
      const words = args.filter((arg, index) => !arg.startsWith("-") && !["--filter", "-F", "-C", "--dir", "--prefix", "-w"].includes(args[index - 1]));
      const [sub, next] = words;
      if (["install", "i", "ci"].includes(sub) || (name === "yarn" && words.length === 0)) return install();
      if (sub === "add") return install(words.slice(1));
      if (sub === "run" || sub === "run-script") return script(next);
      if (sub === "exec" || sub === "dlx" || sub === "x") return next ? devStep({ name: next, path: next, args: words.slice(2) }) : null;
      if (name === "bun" && sub && /\.[mc]?[jt]sx?$/.test(sub)) return null;
      return script(sub);
    }
    case "node":
      return args.includes("--test") ? tests() : null;
    case "pytest":
    case "vitest":
    case "jest":
    case "mocha":
    case "ava":
    case "tox":
    case "nox":
      return tests();
    case "playwright":
      return args[0] === "test" ? tests() : args[0] === "install" ? install() : null;
    case "vite":
    case "next":
    case "astro":
      return args[0] === "build" ? build() : null;
    case "go":
      if (args[0] === "test") return tests();
      if (args[0] === "build") return build();
      if (args[0] === "vet") return lint();
      if (args[0] === "get" || (args[0] === "mod" && args[1] === "tidy")) return install();
      return null;
    case "tsc":
    case "vue-tsc":
    case "mypy":
    case "pyright":
    case "basedpyright":
      return args.includes("-b") || args.includes("--build") ? build() : types();
    case "eslint":
    case "flake8":
    case "pylint":
    case "shellcheck":
    case "golangci-lint":
    case "biome":
    case "oxlint":
    case "stylelint":
      return lint();
    case "ruff":
      return args[0] === "format" ? (args.includes("--check") ? lint() : format()) : lint();
    case "prettier":
    case "black":
    case "isort":
    case "gofmt":
    case "rustfmt":
    case "clang-format":
    case "dprint":
      return args.includes("--check") || args.includes("-l") ? lint() : format();
    case "make":
    case "just":
    case "ninja": {
      const target = args.find((arg) => !arg.startsWith("-") && !arg.includes("="));
      return script(target) ?? (target ? null : build());
    }
    case "xcodebuild":
    case "swift":
      return args.includes("test") ? tests() : args.includes("build") || name === "xcodebuild" ? build() : null;
    case "docker":
      return args[0] === "build" ? build() : null;
    case "pip":
    case "pip3":
      return args[0] === "install" ? install(args.slice(1)) : null;
    case "uv":
      if (args[0] === "sync" || args[0] === "lock") return install();
      if (args[0] === "add") return install(args.slice(1));
      if (args[0] === "pip" && args[1] === "install") return install(args.slice(2));
      return null;
    case "poetry":
      return args[0] === "install" ? install() : args[0] === "add" ? install(args.slice(1)) : null;
    case "brew":
    case "apt":
    case "apt-get":
      return args[0] === "install" ? install(args.slice(1)) : null;
    case "python":
    case "python3": {
      const module = args[args.indexOf("-m") + 1];
      if (!args.includes("-m")) return null;
      if (module === "pytest" || module === "unittest") return tests();
      if (module === "mypy") return types();
      if (module === "pip" && args.includes("install")) return install(args.slice(args.indexOf("install") + 1));
      if (module === "ruff" || module === "black") return lint();
      return null;
    }
    default:
      return null;
  }
}
