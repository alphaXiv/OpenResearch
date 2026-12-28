import { readdir, readFile } from "node:fs/promises";
import { dirname, extname, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const scriptDir = dirname(fileURLToPath(import.meta.url));
const uiDir = resolve(scriptDir, "..");
const sourceDir = resolve(uiDir, "src");
const sourceExtensions = new Set([".ts", ".tsx"]);
const rawRoute = /["'`]\/api\//g;

const rawRouteCallers = new Set([
  "src/api.gen.ts",
  "src/api.ts",
  "src/eventSocket.ts",
  "src/queries/client.ts",
  "src/components/AccountChip.tsx",
  "src/components/AcpAuthDialog.tsx",
  "src/components/HarnessSetupDialog.tsx",
  "src/components/Onboarding.tsx",
  "src/components/ProjectTerminal.tsx",
  "src/components/SettingsPage.tsx",
  "src/components/SshConnectTerminal.tsx",
]);

function location(source, index) {
  const lines = source.slice(0, index).split("\n");
  return { line: lines.length, column: lines.at(-1).length + 1 };
}

async function sourceFiles(directory) {
  const files = [];
  for (const entry of await readdir(directory, { withFileTypes: true })) {
    const path = resolve(directory, entry.name);
    if (entry.isDirectory()) {
      if (entry.name !== "paraglide") files.push(...await sourceFiles(path));
    } else if (sourceExtensions.has(extname(entry.name))) {
      files.push(path);
    }
  }
  return files;
}

async function main() {
  const findings = [];
  for (const file of await sourceFiles(sourceDir)) {
    const name = relative(uiDir, file).split("\\").join("/");
    if (rawRouteCallers.has(name)) continue;
    const source = await readFile(file, "utf8");
    for (const match of source.matchAll(rawRoute)) {
      const line = source.slice(match.index).split("\n")[0];
      findings.push({ file: name, ...location(source, match.index), value: line.trim() });
    }
  }

  if (findings.length === 0) {
    console.log("API route lint passed.");
    return;
  }

  console.error(`API route lint failed: ${findings.length} raw /api/ paths outside the generated client`);
  console.error("Call the command through the api in src/api.ts instead.");
  for (const finding of findings) {
    console.error(`${finding.file}:${finding.line}:${finding.column} ${finding.value}`);
  }
  process.exitCode = 1;
}

await main();
