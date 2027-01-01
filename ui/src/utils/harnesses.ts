import { routePath } from "@/api/apiPath";
import type { Harness, HarnessSetupCommands } from "@/api/api";

export function harnessSetupPath(h: Harness, setup: HarnessSetupCommands | undefined, command: string) {
  if (!setup) return undefined;
  // Install notes quote the vendor one-liner (`curl … | bash`) while the shown
  // setup command fetches to a temp file first, so exact equality would drop the
  // play button from every install note. The shared bootstrap URL identifies it.
  const installsSameSource = setup.installUrl !== null && command.includes(setup.installUrl);
  const action = command === setup.login ? "login" : command === setup.install ? "install" : command === setup.update ? "update" : installsSameSource ? "install" : null;
  if (!action) return undefined;
  if (action !== "install" && (!h.installed || h.installBroken)) return undefined;
  return `${routePath("harnesses.setup", null)}?${new URLSearchParams({ harness: h.id, action, shell: "true" })}`;
}

export function sortHarnesses(harnesses: Harness[]) {
  const rank = (h: Harness) => (h.id === "claude-code" ? 0 : h.id === "codex" ? 1 : h.id === "opencode" ? 2 : 3) * 2 + (h.profile ? 1 : 0);
  return [...harnesses].sort((a, b) => rank(a) - rank(b));
}

export function canConfigureHarness(harness: Harness, remote: boolean, commands?: HarnessSetupCommands) {
  if (harness.needsConfigRepair) return false;
  if (harness.id.startsWith("acp:") && harness.installed && !harness.adapterMissing) return true;
  if (!commands || (harness.logo === "zcode-acp-server" && !harness.installed && !harness.adapterMissing)) return false;
  const signIn = harness.authState === "needsLogin" && (harness.id !== "claude-code" || harness.loginEligible);
  if (remote) return signIn && harness.installed && !harness.installBroken && !harness.adapterMissing;
  return !harness.installed || harness.installBroken || harness.adapterMissing || harness.authState === "unsupported" || signIn;
}

export function opencodeVersion(opencode: Harness | undefined) {
  return opencode?.version?.split(/\s+/).map((token) => token.replace(/^v/, "")).find((token) => /^\d+\.\d+\.\d+/.test(token));
}

export function opencodeMajor(opencode: Harness | undefined) {
  return opencode?.installed && !opencode.installBroken ? Number(opencodeVersion(opencode)?.split(".")[0] ?? 0) : 0;
}
