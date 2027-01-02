import { GlobalRegistrator } from "@happy-dom/global-registrator";
import { readFileSync } from "node:fs";
import { createRequire, registerHooks } from "node:module";
import { after, afterEach, beforeEach } from "node:test";
import { fileURLToPath } from "node:url";
import { format } from "node:util";

const paraglide = new URL("../src/paraglide/", import.meta.url).href;
const compiledParaglide = new URL("../src/paraglide/", import.meta.url).href;
const srcRootUrl = new URL("../src/", import.meta.url).href;
/** @param {string | URL} url */
const source = (url) => readFileSync(new URL(url), "utf8");
const require = createRequire(import.meta.url);
/** @type {unknown} */
const esbuildMod = createRequire(require.resolve("vite"))("esbuild");
const esbuildTransform =
  esbuildMod && typeof esbuildMod === "object" && "transformSync" in esbuildMod && typeof esbuildMod.transformSync === "function"
    ? esbuildMod.transformSync
    : null;

/**
 * @param {string} input
 * @param {Record<string, unknown>} options
 * @returns {string}
 */
function compileTs(input, options) {
  if (!esbuildTransform) throw new Error("esbuild transformSync unavailable");
  /** @type {unknown} */
  const out = Reflect.apply(esbuildTransform, esbuildMod, [input, options]);
  if (out && typeof out === "object" && "code" in out && typeof out.code === "string") {
    return out.code;
  }
  throw new Error("esbuild transformSync returned no code");
}

const tsconfig = source(new URL("../tsconfig.json", import.meta.url));
/** @param {string} src */
const esm = (src) => ({ format: "module", source: src, shortCircuit: true });

/** @param {unknown} err */
function errorCode(err) {
  return err && typeof err === "object" && "code" in err && typeof err.code === "string" ? err.code : "";
}

registerHooks({
  resolve(specifier, context, nextResolve) {
    const nextCtx = { ...context, conditions: [...context.conditions, "browser"] };
    if (specifier.startsWith("@xterm/")) {
      return { url: `${nextResolve(specifier, nextCtx).url}?umd`, shortCircuit: true };
    }
    if (specifier.startsWith("@/")) {
      const rel = srcRootUrl + specifier.slice(2);
      for (const suffix of ["", ".ts", ".tsx", "/index.ts"]) {
        try {
          return nextResolve(rel + suffix, nextCtx);
        } catch (error) {
          const code = errorCode(error);
          if (code !== "ERR_MODULE_NOT_FOUND" && code !== "ERR_UNSUPPORTED_DIR_IMPORT") throw error;
          if (suffix === "/index.ts") throw error;
        }
      }
    }
    if (!specifier.startsWith(".") || !context.parentURL?.startsWith("file:")) {
      return nextResolve(specifier, nextCtx);
    }

    const url = new URL(specifier, context.parentURL).href;
    if (url.startsWith(paraglide)) {
      return { url: compiledParaglide + url.slice(paraglide.length), shortCircuit: true };
    }

    for (const suffix of ["", ".ts", ".tsx", "/index.ts"]) {
      try {
        return nextResolve(specifier + suffix, nextCtx);
      } catch (error) {
        const code = errorCode(error);
        if (code !== "ERR_MODULE_NOT_FOUND" && code !== "ERR_UNSUPPORTED_DIR_IMPORT") throw error;
        if (suffix === "/index.ts") throw error;
      }
    }
    return nextResolve(specifier, nextCtx);
  },
  load(url, context, nextLoad) {
    if (url.endsWith("?umd")) {
      const filePath = fileURLToPath(url);
      /** @type {unknown} */
      const mod = require(filePath);
      const names = mod && typeof mod === "object" ? Object.keys(mod).join(", ") : "";
      return esm(
        `import { createRequire } from "node:module"; const umd = createRequire(import.meta.url)(${JSON.stringify(filePath)}); export const { ${names} } = umd;`,
      );
    }
    if (url.includes("/node_modules/") || !url.startsWith("file:")) return nextLoad(url, context);

    const { pathname, search } = new URL(url);
    if (search === "?raw") return esm(`export default ${JSON.stringify(source(url))};`);
    if (pathname.endsWith(".css")) return esm("");
    if (/\.(svg|png|jpe?g|gif|webp|woff2?)$/.test(pathname)) return esm(`export default ${JSON.stringify(pathname)};`);
    if (!/\.tsx?$/.test(pathname)) return nextLoad(url, context);

    const code = compileTs(source(url), {
      sourcefile: pathname,
      loader: pathname.endsWith("x") ? "tsx" : "ts",
      format: "esm",
      tsconfigRaw: tsconfig,
      define: { "import.meta.env.DEV": "false" },
    });
    return esm(code);
  },
});

GlobalRegistrator.register({
  url: "http://localhost/",
  settings: {
    disableJavaScriptFileLoading: true,
    disableCSSFileLoading: true,
    handleDisabledFileLoadingAsSuccess: true,
    navigation: {
      disableMainFrameNavigation: true,
      disableChildFrameNavigation: true,
      disableChildPageNavigation: true,
    },
  },
});
Object.defineProperty(document, "compatMode", { value: "CSS1Compat" });
HTMLElement.prototype.showPopover = () => {};
HTMLElement.prototype.hidePopover = () => {};

/** @type {unknown} */
const origAnimate = Reflect.get(Element.prototype, "animate");
if (typeof origAnimate === "function") {
  Reflect.set(Element.prototype, "animate", function animateWithCancelGuard(/** @type {unknown[]} */ ...args) {
    /** @type {unknown} */
    const res = Reflect.apply(origAnimate, this, args);
    if (res && typeof res === "object") {
      /** @type {unknown} */
      const addListener = Reflect.get(res, "addEventListener");
      if (typeof addListener === "function") {
        Reflect.apply(addListener, res, [
          "cancel",
          () => {
            /** @type {unknown} */
            const finished = Reflect.get(res, "finished");
            if (finished instanceof Promise) void finished.catch(() => {});
          },
        ]);
      }
    }
    return res;
  });
}
after(() => {
  void GlobalRegistrator.unregister();
});

Reflect.set(globalThis, "IS_REACT_ACT_ENVIRONMENT", true);
/** @type {string[]} */
const actWarnings = [];
const origConsoleError = console.error;
console.error = (/** @type {unknown[]} */ ...args) => {
  const message = format(...args);
  if (message.includes("not wrapped in act(")) actWarnings.push(message.split("\n")[0] ?? message);
  Reflect.apply(origConsoleError, console, args);
};
const failOnActWarnings = () => {
  if (actWarnings.length) throw new Error(actWarnings.splice(0).join("\n"));
};
afterEach(failOnActWarnings);
after(failOnActWarnings);

globalThis.fetch = (input) => {
  const label = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
  return Promise.reject(new Error(`unexpected fetch: ${label}`));
};
/** @type {unknown} */
const ThrowingWebSocket = class {
  /** @param {string | URL} url */
  constructor(url) {
    throw new Error(`unexpected WebSocket: ${String(url)}`);
  }
};
Reflect.set(globalThis, "WebSocket", ThrowingWebSocket);

beforeEach(() => {
  for (const key of Object.keys(sessionStorage)) {
    if (key.startsWith("noted:draft:v1:") || key.startsWith("noted:attempt:v1:")) {
      sessionStorage.removeItem(key);
    }
  }
});
