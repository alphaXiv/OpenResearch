import assert from "node:assert/strict";
import test from "node:test";
import { act, createElement } from "react";
import { matchPluginViewer } from "../src/components/PluginViewerFrame.tsx";
import { SkillsTab } from "../src/components/SkillsTab.tsx";
import { ltr } from "../src/i18n.ts";
import { m } from "../src/paraglide/messages.js";
import { find, render, renderApp, serveApp, settle, type } from "./render.mjs";

const toggleNotesPlugin = {
  id: "toggle-notes",
  name: "toggle-notes",
  displayName: "Toggle Notes",
  version: "1.0.0",
  description: "Collapsible toggle-block research notebook.",
  enabled: true,
  builtin: true,
  source: "builtin",
  skills: ["toggle-notes"],
  mcpServers: [],
  rulesCount: 1,
  templates: [],
  suggestedPrompts: ["Summarize into artifacts/overview.notes.md"],
  viewers: [{ id: "outliner", name: "Toggle Notes Outliner", extensions: [".notes.md", ".toggle.md", ".tnotes"] }],
  bytes: 4096,
  updatedAt: 10,
};

test("matchPluginViewer prefers longest extension suffix and skips disabled plugins", () => {
  const genericMd = {
    ...toggleNotesPlugin,
    id: "generic-md",
    displayName: "Generic MD",
    viewers: [{ id: "md", name: "MD Viewer", extensions: [".md"] }],
  };
  assert.equal(matchPluginViewer([genericMd, toggleNotesPlugin], "study.notes.md?v=1")?.pluginId, "toggle-notes");
  assert.equal(matchPluginViewer([genericMd, toggleNotesPlugin], "plain.md")?.pluginId, "generic-md");
  assert.equal(matchPluginViewer([{ ...toggleNotesPlugin, enabled: false }], "study.notes.md"), null);
});

test("SkillsTab lists plugins, toggles enablement, installs from source, and removes user plugins", async () => {
  const calls = [];
  let plugins = [
    toggleNotesPlugin,
    {
      ...toggleNotesPlugin,
      id: "robotics-pack",
      name: "robotics-pack",
      displayName: "Robotics Pack",
      builtin: false,
      source: "acme/robotics-pack",
      mcpServers: ["robotics-pack__sim"],
      viewers: [{ id: "urdf", name: "URDF Viewer", extensions: [".urdf"] }],
    },
  ];
  serveApp({
    "GET /api/plugins": () => ({ plugins }),
    "GET /api/user-skills": () => ({ skills: [] }),
    "GET /api/latex-templates": () => ({ templates: [] }),
    "PATCH /api/plugins/toggle-notes": (init) => {
      const body = JSON.parse(init.body);
      calls.push(["toggle", body.enabled]);
      plugins = plugins.map((p) => (p.id === "toggle-notes" ? { ...p, enabled: body.enabled } : p));
      return { plugin: plugins[0] };
    },
    "POST /api/plugins": (init) => {
      const body = JSON.parse(init.body);
      calls.push(["install", body.source]);
      const added = { ...toggleNotesPlugin, id: "mol-viewer", displayName: "Mol Viewer", builtin: false, source: body.source };
      plugins = [...plugins, added];
      return { plugin: added, replaced: false };
    },
    "DELETE /api/plugins/robotics-pack": () => {
      calls.push(["delete", "robotics-pack"]);
      plugins = plugins.filter((p) => p.id !== "robotics-pack");
      return { ok: true };
    },
  });

  const { container } = await render(createElement(SkillsTab));
  await settle();

  assert.match(container.textContent, /Toggle Notes/);
  assert.match(container.textContent, /Robotics Pack/);
  assert.match(container.textContent, /\.notes\.md/);

  const toggleSwitch = container.querySelector(`button[role="switch"][aria-label="${m.plugins_toggle_label({ name: ltr("Toggle Notes") })}"]`);
  assert.equal(toggleSwitch?.getAttribute("aria-checked"), "true");
  await act(async () => toggleSwitch.click());
  await settle();
  assert.equal(toggleSwitch.getAttribute("aria-checked"), "false");

  const input = container.querySelector(`input[aria-label="${m.plugins_source_placeholder()}"]`);
  await type(input, "lab/mol-viewer");
  await act(async () => input.closest("form").dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })));
  await settle();
  assert.match(container.textContent, /Mol Viewer/);

  const removeButtons = [...container.querySelectorAll(`button[aria-label="${m.plugins_remove_title()}"]`)];
  assert.equal(removeButtons.length, 2); // Toggle Notes is built-in and has no remove button.
  await act(async () => removeButtons[0].click());
  await settle();
  await act(async () => find("button", m.chat_panel_remove()).click());
  await settle();
  assert.doesNotMatch(container.textContent, /Robotics Pack/);

  assert.deepEqual(calls, [
    ["toggle", false],
    ["install", "lab/mol-viewer"],
    ["delete", "robotics-pack"],
  ]);
});

test("ArtifactsTab renders matching files in sandboxed plugin viewer and toggles back to source", async () => {
  serveApp({
    "GET /api/projects": () => ({ projects: [{ id: "p", name: "Proj" }] }),
    "GET /api/projects/p/files": () => ({
      dir: "/tmp/artifacts",
      truncated: false,
      entries: [{ path: "study.notes.md", name: "study.notes.md", isDir: false, size: 64, modifiedAt: 100, presentation: "text" }],
    }),
    "GET /api/plugins": () => ({ plugins: [toggleNotesPlugin] }),
    "GET /api/plugins/toggle-notes/viewers/outliner": () => ({
      id: "outliner",
      name: "Toggle Notes Outliner",
      extensions: [".notes.md"],
      html: "<!doctype html><html><head></head><body>Outliner</body></html>",
    }),
    "GET /api/projects/p/files/file": () => new Response(
      "# Study\n\n<details><summary>Key point</summary>\n\nBody.\n\n</details>\n",
      { headers: { "Content-Type": "text/markdown; charset=utf-8" } },
    ),
  });

  const pane = encodeURIComponent(JSON.stringify({ kind: "home", view: "artifacts" }));
  const { container } = await renderApp(`/projects/p/tasks/new?pane=${pane}`);

  await act(async () => container.querySelector('[data-keyboard-path="study.notes.md"]').click());
  await settle();

  const iframe = container.querySelector('iframe[title="Toggle Notes Outliner"]');
  assert.ok(iframe);
  assert.equal(iframe.getAttribute("sandbox"), "allow-scripts");
  assert.match(iframe.getAttribute("srcdoc"), /Content-Security-Policy/);

  const sourceBtn = container.querySelector(`button[aria-label="${m.common_view_source()}"]`);
  assert.ok(sourceBtn);
  await act(async () => sourceBtn.click());
  await settle();
  assert.equal(container.querySelector("iframe"), null);
  assert.match(container.textContent, /Key point/);
});
