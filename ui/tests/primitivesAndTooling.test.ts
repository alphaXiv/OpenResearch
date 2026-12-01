import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { cp, mkdir, mkdtemp, readFile, rm, unlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, test } from "node:test";
import { cn } from "../src/components/ui/cn.ts";
import { detectDelimiter, parseCsv } from "../src/csv.ts";
import { fmtBytes, fmtMemory } from "../src/i18n.ts";
import { setLocale } from "../src/locale.ts";

describe("csv", () => {
  test("quoted fields keep delimiters, newlines, and escaped quotes", () => {
    assert.deepEqual(parseCsv('a,"b,c","d\ne","say ""hi"""\n1,2,3,4\n', ","), [
      ["a", "b,c", "d\ne", 'say "hi"'],
      ["1", "2", "3", "4"],
    ]);
  });

  test("CRLF, lone CR, a BOM, and blank lines do not add rows or fields", () => {
    assert.deepEqual(parseCsv("﻿a,b\r\n\r\n1,2\r3,4", ","), [["a", "b"], ["1", "2"], ["3", "4"]]);
  });

  test("a trailing delimiter keeps its empty field", () => {
    assert.deepEqual(parseCsv("a,b,\n1,,", ","), [["a", "b", ""], ["1", "", ""]]);
  });

  test("an unterminated quote runs to the end of the input", () => {
    assert.deepEqual(parseCsv('a,"b\nc', ","), [["a", "b\nc"]]);
  });

  test("the delimiter comes from the extension, then the header line", () => {
    assert.equal(detectDelimiter("x.tsv", "a,b\tc"), "\t");
    assert.equal(detectDelimiter("x.csv", "a;b;c\n1,2,3"), ";");
    assert.equal(detectDelimiter("x.csv", '"a,b,c";d\n'), ";");
    assert.equal(detectDelimiter("x.csv", "only\n1"), ",");
  });
});

test("compact menu font size survives danger colors and supports size overrides", () => {
  assert.equal(cn("text-menu", "text-accent-red"), "text-menu text-accent-red");
  assert.equal(cn("text-menu", "text-sm"), "text-sm");
});

describe("byte sizes", () => {
  const KiB = 1024;
  const MiB = 1024 ** 2;
  const GiB = 1024 ** 3;

  test("byte sizes read in IEC units to three significant figures", () => {
    assert.equal(fmtBytes(0), "0 B");
    assert.equal(fmtBytes(512), "512 B");
    assert.equal(fmtBytes(1023), "1,023 B");
    assert.equal(fmtBytes(1536), "1.5 KiB");
    assert.equal(fmtBytes(512 * KiB), "512 KiB");
    assert.equal(fmtBytes(30 * MiB), "30 MiB");
    assert.equal(fmtBytes(12.34 * MiB), "12.3 MiB");
    assert.equal(fmtBytes(16 * GiB), "16 GiB");
    assert.equal(fmtBytes(3.971 * GiB), "3.97 GiB");
    assert.equal(fmtBytes(2048 * 1024 ** 4), "2,048 TiB");
  });

  test("a size that would round to 1,024 of a unit moves up to the next one", () => {
    assert.equal(fmtBytes(1023.9 * KiB), "1 MiB");
    assert.equal(fmtBytes(1023.4 * KiB), "1,023 KiB");
  });

  test("byte sizes follow the locale's digits and unit names", (t) => {
    t.after(() => setLocale("en"));

    setLocale("ru");
    assert.equal(fmtBytes(3.97 * GiB), "3,97 ГиБ");
    setLocale("fa");
    assert.equal(fmtBytes(512), "۵۱۲ بایت");
  });

  test("installed memory reads like the spec sheet", () => {
    assert.equal(fmtMemory(48 * GiB), "48 GB");
    assert.equal(fmtMemory(62.7 * GiB), "63 GB");
  });
});

describe("style lint", async () => {
  // A non-literal specifier: the script is untyped JavaScript, typed here at the import.
  const script = new URL("../scripts/check-styles.mjs", import.meta.url).href;
  const { findStyleViolations }: {
    findStyleViolations: (source: string, options?: { allowRawColors?: boolean }) => { rule: string; value: string }[];
  } = await import(script);
  const violations = (source: string) => findStyleViolations(source).map(({ rule, value }) => [rule, value]);

  test("style lint rejects arbitrary typography and colors", () => {
    const source = 'className="text-[15px] text-[#def] bg-[red] bg-[var(--surface)] border-[0.5px] from-[red] shadow-[0_0_1px_red] drop-shadow-[0_0_1px_red] inset-shadow-[0_0_1px_red] divide-[tomato]"; const color = "#abc";';
    assert.deepEqual(violations(source), [
      ["arbitrary-text", "text-[15px]"],
      ["arbitrary-color", "text-[#def]"],
      ["arbitrary-color", "bg-[red]"],
      ["arbitrary-color", "bg-[var(--surface)]"],
      ["arbitrary-color", "from-[red]"],
      ["arbitrary-color", "shadow-[0_0_1px_red]"],
      ["arbitrary-color", "shadow-[0_0_1px_red]"],
      ["arbitrary-color", "shadow-[0_0_1px_red]"],
      ["arbitrary-color", "divide-[tomato]"],
      ["raw-color", "#abc"],
    ]);
  });

  test("style lint allows theme aliases, mask positions and theme color definitions", () => {
    const source = 'className="text-sm bg-surface border-[0.5px] mask-b-from-[calc(100%-0.75rem)] mask-linear-to-[90%]"; --surface: oklch(0.9 0 0);';
    assert.deepEqual(findStyleViolations(source, { allowRawColors: true }), []);
  });

  test("style lint allows literal colors only in SVG paint attributes", () => {
    const source = '<svg fill="#123"><path stroke="rgb(1 2 3)" /><stop stopColor="#abcdef" /></svg>; const color = "#456";';
    assert.deepEqual(violations(source), [["raw-color", "#456"]]);
  });
});

describe("catalog lint", () => {
  type Catalog = Record<string, unknown>;

  async function fixture() {
    const root = await mkdtemp(join(tmpdir(), "orx-i18n-"));
    await mkdir(join(root, "scripts"));
    await cp(new URL("../scripts/check-i18n.mjs", import.meta.url), join(root, "scripts/check-i18n.mjs"));
    await cp(new URL("../messages", import.meta.url), join(root, "messages"), { recursive: true });
    await cp(new URL("../project.inlang", import.meta.url), join(root, "project.inlang"), { recursive: true });
    return root;
  }

  const catalog = async (root: string, locale: string): Promise<Catalog> => JSON.parse(await readFile(join(root, "messages", `${locale}.json`), "utf8"));
  const save = (root: string, locale: string, value: Catalog) => writeFile(join(root, "messages", `${locale}.json`), `${JSON.stringify(value, null, 2)}\n`);
  const expectFailure = (root: string, expected: RegExp, message: string) => {
    const result = spawnSync(process.execPath, [join(root, "scripts/check-i18n.mjs")], { encoding: "utf8" });
    assert.notEqual(result.status, 0, message);
    assert.match(result.stderr, expected, message);
  };

  test("catalog lint rejects missing files, key drift, and invalid values", async () => {
    const roots: string[] = [];
    try {
      const missingFile = await fixture(); roots.push(missingFile);
      await unlink(join(missingFile, "messages/fa.json"));
      expectFailure(missingFile, /fa: .*ENOENT/, "missing locale file");

      const missingKey = await fixture(); roots.push(missingKey);
      const zhMissing = await catalog(missingKey, "zh-CN");
      delete zhMissing.common_save;
      await save(missingKey, "zh-CN", zhMissing);
      expectFailure(missingKey, /zh-CN: missing keys: common_save/, "missing key");

      const unexpectedKey = await fixture(); roots.push(unexpectedKey);
      const faUnexpected = await catalog(unexpectedKey, "fa");
      faUnexpected.unexpected_test_key = "اضافی";
      await save(unexpectedKey, "fa", faUnexpected);
      expectFailure(unexpectedKey, /fa: unexpected keys: unexpected_test_key/, "unexpected key");

      for (const [name, value] of [["empty", ""], ["non-string", 7]] as const) {
        const root = await fixture(); roots.push(root);
        const fa = await catalog(root, "fa");
        fa.common_save = value;
        await save(root, "fa", fa);
        expectFailure(root, /empty or non-string values: common_save/, name);
      }
    } finally {
      await Promise.all(roots.map((root) => rm(root, { recursive: true, force: true })));
    }
  });
});
