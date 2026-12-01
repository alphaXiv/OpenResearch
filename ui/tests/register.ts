import { GlobalRegistrator } from "@happy-dom/global-registrator";
import { readFileSync } from "node:fs";
import { createRequire, registerHooks } from "node:module";
import { after, afterEach } from "node:test";
import { fileURLToPath } from "node:url";
import { format } from "node:util";

const paraglide = new URL("../src/paraglide/", import.meta.url).href;
const compiledParaglide = new URL("../node_modules/.cache/paraglide/", import.meta.url).href;

const source = (url: string): string => readFileSync(new URL(url), "utf8");
const require = createRequire(import.meta.url);
// esbuild comes with Vite, which compiles the app the same way.
const { transformSync } = createRequire(require.resolve("vite"))("esbuild") as {
  transformSync: (
    input: string,
    options: {
      sourcefile: string;
      loader: "ts" | "tsx";
      format: "esm";
      tsconfigRaw: string;
      define: Record<string, string>;
    },
  ) => { code: string };
};
const tsconfig = source(new URL("../tsconfig.json", import.meta.url).href);
const esm = (code: string) => ({ format: "module" as const, source: code, shortCircuit: true });

registerHooks({
  resolve(specifier, context, nextResolve) {
    // Packages resolve to their browser builds, as Vite bundles them.
    const nextContext = { ...context, conditions: [...context.conditions, "browser"] };
    if (specifier.startsWith("@xterm/")) {
      return { url: `${nextResolve(specifier, nextContext).url}?umd`, shortCircuit: true };
    }
    if (!specifier.startsWith(".") || !context.parentURL?.startsWith("file:")) {
      return nextResolve(specifier, nextContext);
    }

    const url = new URL(specifier, context.parentURL).href;
    if (url.startsWith(paraglide)) {
      return { url: compiledParaglide + url.slice(paraglide.length), shortCircuit: true };
    }

    for (const suffix of ["", ".ts", ".tsx"]) {
      try {
        return nextResolve(specifier + suffix, nextContext);
      } catch (error) {
        const code = (error as NodeJS.ErrnoException).code;
        if (code !== "ERR_MODULE_NOT_FOUND" && code !== "ERR_UNSUPPORTED_DIR_IMPORT") throw error;
      }
    }
    return nextResolve(`${specifier}/index.ts`, nextContext);
  },
  load(url, context, nextLoad) {
    if (url.endsWith("?umd")) {
      const path = fileURLToPath(url);
      const names = Object.keys(require(path) as Record<string, unknown>).join(", ");
      return esm(
        `import { createRequire } from "node:module"; const umd = createRequire(import.meta.url)(${JSON.stringify(path)}); export const { ${names} } = umd;`,
      );
    }
    if (url.includes("/node_modules/") || !url.startsWith("file:")) return nextLoad(url, context);

    const { pathname, search } = new URL(url);
    if (search === "?raw") return esm(`export default ${JSON.stringify(source(url))};`);
    if (pathname.endsWith(".css")) return esm("");
    if (/\.(svg|png|jpe?g|gif|webp|woff2?)$/.test(pathname)) return esm(`export default ${JSON.stringify(pathname)};`);
    if (!/\.tsx?$/.test(pathname)) return nextLoad(url, context);

    const { code } = transformSync(source(url), {
      sourcefile: pathname,
      loader: pathname.endsWith("x") ? "tsx" : "ts",
      format: "esm",
      tsconfigRaw: tsconfig,
      // Vite's build-time constants, as a production build sees them.
      define: { "import.meta.env.DEV": "false" },
    });
    return esm(code);
  },
});

// Tests never reach the network: happy-dom loads no scripts, styles or frames, and the app's fetch fails unless a test serves it.
GlobalRegistrator.register({
  url: "http://localhost/",
  settings: {
    disableJavaScriptFileLoading: true,
    disableCSSFileLoading: true,
    handleDisabledFileLoadingAsSuccess: true,
    navigation: { disableMainFrameNavigation: true, disableChildFrameNavigation: true, disableChildPageNavigation: true },
  },
});
// happy-dom has no compatMode, which KaTeX reads as quirks mode.
Object.defineProperty(document, "compatMode", { value: "CSS1Compat" });
// happy-dom has no popover API, which tooltips open on focus.
HTMLElement.prototype.showPopover = HTMLElement.prototype.hidePopover = () => {};
// Browsers mark an animation's `finished` promise handled, so cancelling one nobody awaits isn't an unhandled rejection; happy-dom doesn't.
const { animate } = Element.prototype;
Element.prototype.animate = function (...args) {
  const animation = animate.apply(this, args);
  animation.addEventListener("cancel", () => { void animation.finished.catch(() => {}); });
  return animation;
};
after(() => GlobalRegistrator.unregister());

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const actWarnings: string[] = [];
const { error } = console;
console.error = (...args: unknown[]) => {
  const message = format(...args);
  if (message.includes("not wrapped in act(")) actWarnings.push(message.split("\n")[0]);
  error(...args);
};
const failOnActWarnings = () => {
  if (actWarnings.length) throw new Error(actWarnings.splice(0).join("\n"));
};
afterEach(failOnActWarnings);
after(failOnActWarnings);

globalThis.fetch = async (input) => { throw new Error(`unexpected fetch: ${String(input)}`); };
globalThis.WebSocket = class {
  constructor(url: string | URL) { throw new Error(`unexpected WebSocket: ${String(url)}`); }
} as unknown as typeof WebSocket;
