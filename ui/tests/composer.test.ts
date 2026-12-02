import assert from "node:assert/strict";
import { describe, test } from "node:test";

import type { SkillInfo } from "../src/api.ts";
import {
  commandMatchesQuery,
  commandsForHarness,
  effectiveCommandPlanMode,
  insertSlashCommand,
  parseComposerCommand,
  removeSlashCommand,
  slashCommandContext,
  splitCommandTokens,
} from "../src/composerCommands.ts";
import type { SlashCommandContext } from "../src/composerCommands.ts";
import {
  attachmentToken,
  citedAttachments,
  composerStashContent,
  createComposerState,
  EMPTY_COMPOSER_STASH,
  withoutAttachmentTokens,
} from "../src/composerStash.ts";
import type { ComposerAttachment, ComposerStash } from "../src/composerStash.ts";

describe("composer commands", () => {
  const ALL_COMMANDS = ["compact", "copy", "export", "goal", "model", "new", "plan", "resume", "side"];

  const commandNamed = (commands: SkillInfo[], name: string): SkillInfo => {
    const command = commands.find((item) => item.name === name);
    assert.ok(command, `no ${name} command`);
    return command;
  };

  const contextAt = (text: string, cursor: number): SlashCommandContext => {
    const context = slashCommandContext(text, cursor);
    assert.ok(context, `no slash context at ${cursor} in ${JSON.stringify(text)}`);
    return context;
  };

  const isWrite = (name: string) => name === "write";

  test("every harness gets the same commands ahead of its skills", () => {
    const skills: SkillInfo[] = [{ name: "review", description: "Review", source: "user" }];
    for (const activation of ["command", "permission"] as const) {
      assert.deepEqual(commandsForHarness(skills, activation).map((item) => item.name), [
        ...ALL_COMMANDS,
        "review",
      ]);
    }
  });

  test("Plan is only offered where the harness can plan", () => {
    assert.deepEqual(
      commandsForHarness([], null).map((item) => item.name),
      ALL_COMMANDS.filter((name) => name !== "plan"),
    );
  });

  test("unsupported compaction stays recognizable but disabled in the command menu", () => {
    const unsupported = commandNamed(commandsForHarness([], null, false), "compact");
    const supported = commandNamed(commandsForHarness([], null, true), "compact");
    assert.equal(unsupported.disabled, true);
    assert.equal(supported.disabled, false);
    assert.ok(commandMatchesQuery(unsupported, "summarize"));
    for (const text of ["/compact", "/summarize"]) {
      assert.deepEqual(parseComposerCommand(text, null), { name: "compact", prompt: "" });
    }
  });

  test("built-in commands replace user-skill collisions, aliases included", () => {
    const skills: SkillInfo[] = [
      { name: "PLAN", description: "Legacy collision", source: "user" },
      { name: "export", description: "Collision", source: "builtin" },
      { name: "clear", description: "Alias collision", source: "user" },
      { name: "export", description: "Plugin collision", source: "user", plugin: "acme" },
      { name: "review", description: "Review", source: "user" },
    ];
    const commands = commandsForHarness(skills, "command");
    // A plugin's skill is inserted and resolved by its bare name too, so it
    // shadows just like any other; only names that cannot collide survive.
    assert.deepEqual(commands.map((item) => item.name), [...ALL_COMMANDS, "review"]);
    assert.ok(commands.filter((item) => item.name !== "review").every((item) => item.source === "command"));
  });

  test("Plan is recognized and removed anywhere in the message", () => {
    assert.deepEqual(parseComposerCommand("/plan", "command"), { name: "plan", prompt: "" });
    assert.deepEqual(parseComposerCommand("investigate /PLAN this", "command"), {
      name: "plan",
      prompt: "investigate this",
    });
    assert.deepEqual(parseComposerCommand("first\n/plan\nsecond /plan", "permission"), {
      name: "plan",
      prompt: "first\nsecond",
    });
    assert.equal(parseComposerCommand("/planner", "command"), null);
    assert.equal(parseComposerCommand("https://example.com/plan", "command"), null);
  });

  test("aliases run their command without being listed separately", () => {
    const menu = commandsForHarness([], "command");
    assert.deepEqual(menu.map((item) => item.name), ALL_COMMANDS);
    assert.deepEqual(parseComposerCommand("/clear", null), { name: "new", prompt: "" });
    assert.deepEqual(parseComposerCommand("/summarize", null), { name: "compact", prompt: "" });
    assert.deepEqual(parseComposerCommand("  /CLEAR  ", null), { name: "new", prompt: "" });
    assert.equal(parseComposerCommand("/cleared", null), null);
    assert.ok(commandMatchesQuery(commandNamed(menu, "new"), "cle"));
    assert.ok(!commandMatchesQuery(commandNamed(menu, "copy"), "cle"));
    assert.ok(!commandMatchesQuery({ name: "review", description: "", source: "user" }, "cle"));
  });

  test("Goal takes the rest of the message, but only when it leads", () => {
    assert.deepEqual(parseComposerCommand("/goal ship the sweep", "command"), {
      name: "goal",
      prompt: "ship the sweep",
    });
    assert.deepEqual(parseComposerCommand("/goal", "command"), { name: "goal", prompt: "" });
    assert.deepEqual(parseComposerCommand("/goal clear", "command"), { name: "goal", prompt: "clear" });
    assert.equal(parseComposerCommand("remind me what the /goal was", "command"), null);
    assert.equal(parseComposerCommand("/goalie", "command"), null);
    assert.deepEqual(parseComposerCommand("/goal keep the /plan in sync", "command"), {
      name: "goal",
      prompt: "keep the /plan in sync",
    });
  });

  test("Side takes its first question from the rest of the message", () => {
    assert.deepEqual(parseComposerCommand("/side why did loss spike?", "command"), {
      name: "side",
      prompt: "why did loss spike?",
    });
    assert.deepEqual(parseComposerCommand("/side", null), { name: "side", prompt: "" });
    assert.equal(parseComposerCommand("ask in a /side chat", "command"), null);
    assert.equal(parseComposerCommand("/sidebar", "command"), null);
  });

  test("only Plan composes with a prompt; the rest must be the whole message", () => {
    assert.deepEqual(parseComposerCommand("/export", null), { name: "export", prompt: "" });
    assert.equal(parseComposerCommand("/plan", null), null);
    assert.equal(parseComposerCommand("/newer idea", "command"), null);
    for (const text of [
      "what does /clear do?",
      "the files under /export are stale",
      "/copy this file for me",
    ])
      assert.equal(parseComposerCommand(text, "command"), null);
    assert.deepEqual(parseComposerCommand("/plan the /export flow", "command"), {
      name: "plan",
      prompt: "the /export flow",
    });
  });

  test("slash context follows the caret anywhere in the message", () => {
    assert.deepEqual(slashCommandContext("/pl", 3), { query: "pl", start: 0, end: 3 });
    assert.deepEqual(slashCommandContext("investigate /pl now", 15), {
      query: "pl",
      start: 12,
      end: 15,
    });
    assert.deepEqual(slashCommandContext("investigate / now", 13), {
      query: "",
      start: 12,
      end: 13,
    });
    assert.equal(slashCommandContext("investigate/path", 16), null);
    // Where onChange looks once the space that finished a command lands.
    assert.deepEqual(slashCommandContext("investigate /plan now", 17), {
      query: "plan",
      start: 12,
      end: 17,
    });
  });

  test("known command tokens split out wherever they were typed", () => {
    assert.deepEqual(splitCommandTokens("use the /write skill", isWrite), [
      { text: "use the ", command: false },
      { text: "/write", command: true },
      { text: " skill", command: false },
    ]);
    assert.deepEqual(splitCommandTokens("/Write now", isWrite), [
      { text: "/Write", command: true },
      { text: " now", command: false },
    ]);
    assert.deepEqual(splitCommandTokens("/write ", isWrite), [
      { text: "/write", command: true },
      { text: " ", command: false },
    ]);
    assert.deepEqual(splitCommandTokens("", isWrite), []);
    assert.deepEqual(splitCommandTokens("no commands here", isWrite), [
      { text: "no commands here", command: false },
    ]);
    assert.deepEqual(splitCommandTokens("/unknown /src/write https://x.dev/write", isWrite), [
      { text: "/unknown /src/write https://x.dev/write", command: false },
    ]);
  });

  test("splitting a message loses nothing — the chips are painted by offset", () => {
    for (const text of [
      "use the /write skill",
      "/write",
      "  /write  two  spaces  ",
      "line one\n/write args\n\nline three",
      "/write/write /write\t/write",
    ])
      assert.equal(
        splitCommandTokens(text, isWrite)
          .map((segment) => segment.text)
          .join(""),
        text,
      );
  });

  test("picking a command replaces the token in place", () => {
    const text = "look at /wr now";
    // The caret lands in the args, past the space that already followed.
    assert.deepEqual(insertSlashCommand(text, contextAt(text, 11), "write"), {
      text: "look at /write now",
      cursor: 15,
    });
    // A command ending the draft gets the space its args will need.
    const tail = "look at /wr";
    assert.deepEqual(insertSlashCommand(tail, contextAt(tail, 11), "write"), {
      text: "look at /write ",
      cursor: 15,
    });
  });

  test("removing a slash command preserves the surrounding message", () => {
    assert.deepEqual(
      removeSlashCommand("/plan investigate", { query: "plan", start: 0, end: 5 }),
      { text: "investigate", cursor: 0 },
    );
    assert.deepEqual(
      removeSlashCommand("investigate /plan this", { query: "plan", start: 12, end: 17 }),
      { text: "investigate this", cursor: 12 },
    );
    assert.deepEqual(removeSlashCommand("investigate /plan", { query: "plan", start: 12, end: 17 }), {
      text: "investigate",
      cursor: 11,
    });
  });

  test("a requested toggle overrides pending Plan state for an immediate send", () => {
    assert.equal(effectiveCommandPlanMode("command", undefined, false), false);
    assert.equal(effectiveCommandPlanMode("command", undefined, true), true);
    assert.equal(effectiveCommandPlanMode("command", true, false), true);
    assert.equal(effectiveCommandPlanMode("command", false, true), false);
    assert.equal(effectiveCommandPlanMode("permission", true, true), undefined);
    assert.equal(effectiveCommandPlanMode("command", undefined, null), undefined);
  });
});

describe("composer stash", () => {
  const PREFILL = "Run the Muon matrix LR 2× probe experiment";

  const stash = (fields: Partial<ComposerStash>): ComposerStash => ({ ...EMPTY_COMPOSER_STASH, ...fields });

  const attachment = (id: number, mediaType: string): ComposerAttachment => ({
    id,
    dataUrl: `data:,${id}`,
    mediaType,
    size: 1,
  });

  test("an empty composer leaves nothing behind", () => {
    assert.equal(composerStashContent(stash({}), null), null);
  });

  test("an untouched demo prefill leaves nothing behind", () => {
    assert.equal(composerStashContent(stash({ draft: PREFILL }), PREFILL), null);
  });

  test("a prefill edited by the user is stashed as their draft", () => {
    const live = stash({ draft: `${PREFILL} but on GPU` });
    assert.equal(composerStashContent(live, PREFILL)?.draft, live.draft);
    // An attachment paired with the untouched prefill is still user content.
    const withFile = stash({ draft: PREFILL, attachments: [attachment(1, "image/png")] });
    assert.ok(composerStashContent(withFile, PREFILL));
  });

  test("stashed annotations drop their transcript DOM ranges", () => {
    const live = stash({ annotations: [{ id: "a1", text: "selected", range: document.createRange() }] });
    assert.deepEqual(composerStashContent(live, null)?.annotations, [{ id: "a1", text: "selected" }]);
  });

  test("an unconfirmed send remains stashed even if its draft is cleared", () => {
    const live = stash({ unconfirmedSend: "network" });
    assert.deepEqual(composerStashContent(live, null), live);
    assert.equal(composerStashContent({ ...live, unconfirmedSend: null }, null), null);
  });

  test("machines with cloned project and chat IDs keep their prompt seeds and failed drafts separate", () => {
    const alpha = createComposerState();
    const beta = createComposerState();
    alpha.seedComposer("same-project", "Reproduce Alpha");
    beta.seedComposer("same-project", "Reproduce Beta");
    alpha.composerStashes.set("same-chat", stash({ draft: "Alpha draft" }));
    assert.equal(alpha.composerSeed("same-project"), "Reproduce Alpha");
    assert.equal(beta.composerSeed("same-project"), "Reproduce Beta");
    assert.equal(beta.composerStashes.has("same-chat"), false);
    alpha.forgetComposerSeed("same-project");
    assert.equal(beta.composerSeed("same-project"), "Reproduce Beta");
  });

  test("a draft sends the attachments it cites, renumbered in order of mention", () => {
    const image = attachment(7, "image/png");
    const pdf = attachment(3, "application/pdf");
    const deleted = attachment(9, "image/png");
    assert.deepEqual(
      citedAttachments("see [PDF #3] then [Image #7], again [PDF #3], and [Image #42]", [image, pdf, deleted]),
      { text: "see [PDF #1] then [Image #2], again [PDF #1], and [Image #42]", attachments: [pdf, image] },
    );
  });

  test("any other file is cited as a file and renumbered with the rest", () => {
    const svg = attachment(4, "image/svg+xml");
    const notes = attachment(5, "application/octet-stream");
    assert.equal(attachmentToken(svg), "[File #4]");
    assert.deepEqual(
      citedAttachments("[File #5] and [File #4]", [svg, notes]),
      { text: "[File #1] and [File #2]", attachments: [notes, svg] },
    );
  });

  test("a sent message hides its attachment tokens but keeps the user's spacing", () => {
    assert.equal(withoutAttachmentTokens("[Image #1] [File #2] What does this show?"), "What does this show?");
    assert.equal(withoutAttachmentTokens("see [Image #1] here"), "see here");
    assert.equal(withoutAttachmentTokens("[PDF #1]\n```\ndef f():\n    return  1\n```"), "```\ndef f():\n    return  1\n```");
    assert.equal(withoutAttachmentTokens("[File #1]\n    indented"), "    indented");
  });

  test("a seeded composer carries the text without the attachments it cites", () => {
    const state = createComposerState();
    state.seedComposer("p", "Compare [Image #1] with the paper");
    assert.equal(state.composerSeed("p"), "Compare  with the paper");
    state.seedComposer("q", "[PDF #2]");
    assert.equal(state.composerSeed("q"), null);
  });
});
