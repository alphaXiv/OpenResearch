import assert from "node:assert/strict";
import { describe, test } from "node:test";
import { formatAcpCommand, nativeOptions, parseAcpCommand, sessionAcpHarness, validAcpLaunch } from "../src/acp.ts";
import { tidyModelName as tidy, type AgentSelection, type ChatSession, type Experiment, type Harness, type ModelName, type ModelVariant, type Run, type RunStatus } from "../src/api.ts";
import {
  buildHistoryNodes,
  diffBaseOf,
  groupHistory,
  laneCount,
  layoutChronological,
  layoutLineage,
  originOf,
  splitExperimentTitle,
  type HistoryRow,
} from "../src/components/experimentLineageModel.ts";
import { defaultOffer, groupModelLines, newLines, variantOffer, type ModelOffer } from "../src/modelLines.ts";
import { deriveComposerSelection as derive, harnessDisplayName, selectionHarness } from "../src/modelSelection.ts";
import { m } from "../src/paraglide/messages.js";
import { codex, session } from "./chat.ts";
import { model } from "./models.ts";

describe("ACP", () => {
  const acpHarness = (saved: ChatSession | null, catalog: Harness | undefined): Harness => {
    const harness = sessionAcpHarness(saved, catalog);
    assert.ok(harness);
    return harness;
  };

  test("a pasted ACP command preserves quoted paths and argument boundaries", () => {
    assert.deepEqual(parseAcpCommand('kimi acp'), { executable: 'kimi', arguments: ['acp'] });
    assert.deepEqual(parseAcpCommand('"/tmp/My Agent" --profile "two words" --empty \'\''), {
      executable: '/tmp/My Agent', arguments: ['--profile', 'two words', '--empty', ''],
    });
    assert.deepEqual(parseAcpCommand('C:\\Tools\\agent.exe --acp'), { executable: 'C:\\Tools\\agent.exe', arguments: ['--acp'] });
    assert.deepEqual(parseAcpCommand('agent --profile \\\n acp'), { executable: 'agent', arguments: ['--profile', 'acp'] });
  });

  test("saved launch configurations round trip without evaluating special characters", () => {
    const executable = "/tmp/agent's folder/agent";
    const args = ['two words', '"quoted"', "it's literal", '$HOME', '$(touch never)', '`touch never`', '', 'a; b', 'one\ntwo', 'C:\\Program Files\\agent'];
    assert.deepEqual(parseAcpCommand(formatAcpCommand(executable, args)), { executable, arguments: args });
  });

  test("incomplete commands and shell operations cannot silently become a different launch", () => {
    for (const command of ['', '   ', 'agent "unclosed', "agent 'unclosed", 'agent \\', 'agent | other', 'agent && other', 'agent; other', 'agent > output', 'agent < input', 'agent $(other)', 'agent $HOME', 'agent `other`', 'KEY=value agent', 'agent\nother', './agent --acp', 'agent "bad\0argument"']) {
      assert.equal(parseAcpCommand(command), null, command);
    }
  });

  test("native controls retain opaque IDs, grouped choices, and agent ordering", () => {
    const configuration = { configOptions: [
      { id: "model-id", name: "Choose model", category: "model", type: "select", currentValue: "a", options: [{ value: "a", name: "First" }, { group: "g", name: "Group", options: [{ value: "b", name: "Second" }] }] },
      { id: "thinking", name: "Effort", type: "select", currentValue: "native/high", options: [{ value: "native/high", name: "Think hard" }] },
      { id: "unknown", type: "boolean", currentValue: true },
    ] };
    const options = nativeOptions(configuration);
    assert.deepEqual(options.map((option) => option.id), ["model-id", "thinking"]);
    assert.deepEqual(options[0].choices.map((choice) => choice.id), ["a", "b"]);
    assert.equal(options[0].choices[1].description, "Group");
    const changed = nativeOptions({ configOptions: [{ ...configuration.configOptions[1], currentValue: "low", options: [{ value: "low", name: "Low" }] }] });
    assert.equal(changed[0].currentValue, "low");
    assert.equal(changed[0].choices.length, 1);
  });

  test("session labels and models survive removal of a saved harness", () => {
    const harness = acpHarness(session("s", { harness: "acp:stable-id", harnessName: "My agent", nativeModels: [model("native/model", "Native Model")] }), undefined);
    assert.equal(harness.name, "My agent");
    assert.equal(harness.agentReady, true);
    assert.equal(harness.supportsCompaction, false);
    assert.deepEqual(harness.models.map((row) => row.displayName), ["Native Model"]);
    assert.equal(harness.options?.permissionModes.length, 0);
  });

  test("modern options take precedence and unsupported controls keep defaults", () => {
    assert.deepEqual(nativeOptions({ configOptions: [], modes: { currentModeId: "plan", availableModes: [{ id: "plan", name: "Plan" }] } }), []);
    assert.deepEqual(nativeOptions(null), []);
    assert.equal(nativeOptions({ modes: { currentModeId: "ask", availableModes: [{ id: "ask", name: "Ask" }] } })[0].currentValue, "ask");
  });

  test("an uninitialized ACP chat uses the discovered catalog until native options arrive", () => {
    const catalog: Harness = { ...codex, id: "acp:stable-id", name: "Agent", models: [model("a", "Model A"), model("b", "Model B")] };
    const chat = session("s", { harness: catalog.id, nativeConfiguration: {}, nativeModels: null });
    assert.deepEqual(acpHarness(chat, catalog).models, catalog.models);
    chat.nativeModels = [model("c", "Session Model")];
    assert.deepEqual(acpHarness(chat, catalog).models.map((row) => row.id), ["c"]);
  });

  test("ACP approval controls use the server's capabilities and preserve native settings", () => {
    const catalog: Harness = {
      ...codex,
      id: "acp:test",
      options: { permissionModes: [{ id: "ask", label: "ask" }, { id: "auto-approve", label: "auto-approve" }], defaultPermissionMode: "ask", reasoningLevels: [] },
    };
    const chat = session("s", { harness: catalog.id, nativeConfiguration: { configOptions: [
      { id: "effort", name: "Thinking", type: "select", currentValue: "high", options: [{ value: "high", name: "High" }] },
    ] } });
    const harness = acpHarness(chat, catalog);
    assert.deepEqual(harness.options?.permissionModes.map((choice) => choice.label), [m.acp_approval_ask(), m.acp_approval_auto()]);
    assert.equal(harness.options?.defaultPermissionMode, "ask");
    assert.equal(acpHarness(null, catalog).options?.permissionModes[1].label, m.acp_approval_auto());
    assert.equal(nativeOptions(chat.nativeConfiguration)[0].id, "effort");
    const withoutOptions: Harness = { ...catalog, options: undefined };
    assert.deepEqual(acpHarness(chat, withoutOptions).options?.permissionModes, []);
  });

  test("the settings form validates launch fields without interpreting argument boundaries", () => {
    assert.equal(validAcpLaunch("Agent", "dsh", ["--profile", "acp"]), true);
    assert.equal(validAcpLaunch("Agent", "/tmp/agent with spaces", ["two words", '\"quotes\"', "$(untouched)", ""]), true);
    const invalid: [string, string, string[]][] = [["", "agent", []], ["Agent", "  ", []], ["Agent", "./agent", []], ["Agent", "agent", ["bad\0argument"]]];
    for (const [name, executable, args] of invalid) {
      assert.equal(validAcpLaunch(name, executable, args), false);
    }
  });
});

describe("model lines", () => {
  const PLAIN: ModelVariant = { effort: null, speed: null, fast: false, thinking: false, context: null };
  /** An offer of a model as the server names it: `key` is `family@version`. */
  const offer = (tile: string, id: string, label: string, family: string, version: number[] | null, fields: Partial<ModelName> = {}): ModelOffer<string> => ({
    tile,
    model: model(id, label, { key: version ? `${family}@${version.join(".")}` : family, family, series: family, version, label, ...fields }),
  });

  test("offers of one key read as one line, named by the catalog that spells it most fully", () => {
    const lines = groupModelLines([
      offer("codex", "gpt-6.1-sol", "GPT-6.1-Sol", "gpt sol", [6, 1]),
      offer("go", "opencode-go/claude-haiku-5-5", "Claude Haiku 5.5", "claude haiku", [5, 5]),
      offer("claude", "haiku", "Haiku 5.5", "claude haiku", [5, 5]),
    ]);
    assert.deepEqual(lines.map((line) => [line.label, line.offers.map((o) => o.tile)]), [
      ["GPT-6.1-Sol", ["codex"]],
      ["Claude Haiku 5.5", ["go", "claude"]],
    ]);
  });

  test("a tile runs its plainest variant, and switching one keeps the rest the catalog allows", () => {
    const variant = (id: string, rank: number, fields: Partial<ModelVariant>) => offer("cursor", id, "Claude Opus 5.5", "claude opus", [5, 5], { variant: { ...PLAIN, context: "1m", ...fields }, variantRank: rank });
    const [line] = groupModelLines([
      variant("claude-opus-5-5-low", 2, { effort: "low" }),
      variant("claude-opus-5-5-medium", 1, { effort: "medium" }),
      variant("claude-opus-5-5-medium-fast", 3, { effort: "medium", speed: "fast", fast: true }),
      variant("claude-opus-5-5-xhigh", 2, { effort: "xhigh" }),
    ]);
    const plain = defaultOffer(line.offers);
    assert.ok(plain);
    assert.equal(plain.model.id, "claude-opus-5-5-medium");
    assert.equal(variantOffer(line.offers, plain.model.parsed.variant, { speed: "fast" })?.model.id, "claude-opus-5-5-medium-fast");
    assert.equal(variantOffer(line.offers, plain.model.parsed.variant, { effort: "max" }), undefined);
  });

  test("a newer version in a series makes the older ones old, behind the newest", () => {
    const lines = groupModelLines([
      offer("codex", "gpt-5.6-sol", "GPT-5.6-Sol", "gpt sol", [5, 6]),
      offer("codex", "gpt-6.1-sol", "GPT-6.1-Sol", "gpt sol", [6, 1]),
      offer("codex", "gpt-6-luna", "GPT-6 Luna", "gpt luna", [6]),
      offer("go", "opencode-go/kimi-k3", "Kimi K3", "k kimi", [3]),
      offer("go", "opencode-go/kimi-k3.1-pro", "Kimi K3.1 Pro", "k kimi pro", [3, 1], { series: "k kimi" }),
      offer("zen", "opencode/big-pickle", "Big Pickle", "big pickle", null),
    ]);
    assert.deepEqual(lines.map((line) => [line.label, line.older]), [
      ["GPT-6.1-Sol", false],
      ["GPT-5.6-Sol", true],
      ["GPT-6 Luna", false],
      ["Kimi K3", true],
      ["Kimi K3.1 Pro", false],
      ["Big Pickle", false],
    ]);
  });

  test("a model is new for a week after models.dev dates its release, whichever day an agent starts offering it", () => {
    const lines = groupModelLines([
      offer("opencode", "anthropic/claude-fable-5-2", "Claude Fable 5.2", "claude fable", [5, 2]),
      offer("opencode", "anthropic/claude-fable-5-1", "Claude Fable 5.1", "claude fable", [5, 1]),
      offer("claude", "haiku", "Haiku 5.5", "claude haiku", [5, 5]),
      offer("opencode", "openai/gpt-6.1-terra", "GPT-6.1 Terra", "gpt terra", [6, 1]),
      offer("opencode", "opencode/deepseek-v4.1-flash-free", "DeepSeek V4.1 Flash", "deepseek flash", [4, 1], { key: "deepseek flash@4.1:free" }),
      offer("codex", "gpt-6.1-sol", "GPT-6.1-Sol", "gpt sol", [6, 1]),
    ]);
    const releases = {
      "claude fable@5.2": "2026-11-09",
      "claude fable@5.1": "2026-11-10",
      "claude haiku@5.5": "2026-10-07",
      "gpt terra@6.1": "2026-11-12",
      "deepseek flash@4.1": "2026-11-11",
      "gpt sol@6.1": "2026-11-17",
    };
    const on = (day: number, hour: number) => new Date(2026, 10, day, hour).getTime();
    const named = (now: number) => newLines(lines, releases, now).map((line) => line.label);

    assert.deepEqual(named(on(15, 23)), ["GPT-6.1 Terra", "DeepSeek V4.1 Flash", "Claude Fable 5.2"]);
    assert.deepEqual(named(on(16, 0)), ["GPT-6.1 Terra", "DeepSeek V4.1 Flash"]);
    assert.deepEqual(named(on(17, 0)), ["GPT-6.1-Sol", "GPT-6.1 Terra", "DeepSeek V4.1 Flash"]);
  });
});

describe("model selection", () => {
  const selection = (chosen: string | null): AgentSelection => ({
    harness: "codex",
    model: chosen,
    serviceTier: null,
    permissionMode: "auto",
    reasoningLevel: "high",
  });

  const harness = (...models: string[]): Harness => ({
    ...codex,
    models: models.map((id) => model(id)),
    options: { permissionModes: [], ...codex.options, reasoningLevels: [{ id: "default", label: "Default" }, { id: "high", label: "High" }] },
  });

  const claude: Harness = { ...codex, id: "claude-code", name: "Claude Code", models: [model("opus", "Opus 5.5")] };

  test("a saved model the catalog doesn't list survives composer reconciliation and send", () => {
    const saved = "gpt-6-preview";
    const result = derive(selection(saved), harness("gpt-5.5", "gpt-5.6-sol"));

    assert.equal(result?.model, saved);
    // Both new-session creation and turn sends consume this derived selection.
    const outgoing = { model: result?.model, reasoningLevel: result?.reasoningLevel };
    assert.deepEqual(outgoing, { model: saved, reasoningLevel: "high" });
  });

  test("catalog refreshes do not replace a saved model", () => {
    const saved = selection("provider/new-model");
    assert.equal(derive(saved, harness("old-model"))?.model, saved.model);
    assert.equal(derive(saved, harness("different-model", "new-default"))?.model, saved.model);
    assert.equal(derive(saved, harness())?.model, saved.model);
  });

  test("a missing model is never inferred from the catalog", () => {
    assert.equal(derive(selection(null), harness("gpt-6.10-sol"))?.model, null);
    assert.equal(derive({ ...selection(null), harness: "claude-code" }, claude)?.model, null);
  });

  test("catalog models still reconcile their model-specific settings", () => {
    const catalog: Harness = { ...harness(), models: [{
      ...model("gpt-5.5"),
      serviceTiers: [{ id: "priority", label: "Fast" }],
      reasoningLevels: [{ id: "low", label: "Low" }, { id: "medium", label: "Medium" }],
      defaultReasoningLevel: "medium",
    }] };
    const result = derive(selection("gpt-5.5"), catalog);

    assert.equal(result?.model, "gpt-5.5");
    assert.equal(result?.serviceTier, "default");
    assert.equal(result?.reasoningLevel, "medium");
  });

  test("a selection finds its agent's entry, and its account's when it names one", () => {
    const own = claude;
    const work: Harness = { ...claude, profile: { id: "claude-0123456789", name: "Work" } };
    const second: Harness = { ...claude, profile: { id: "claude-abcdefghij", name: "Claude Code 2" } };
    const harnesses = [work, own, second];
    assert.equal(selectionHarness(harnesses, { harness: "claude-code", profile: null }), own);
    assert.equal(selectionHarness(harnesses, { harness: "claude-code" }), own);
    assert.equal(selectionHarness(harnesses, { harness: "claude-code", profile: "claude-0123456789" }), work);
    // A removed account matches nothing rather than the user's own sign-in.
    assert.equal(selectionHarness(harnesses, { harness: "claude-code", profile: "claude-removed000" }), undefined);
    assert.equal(selectionHarness(harnesses, null), undefined);
    assert.equal(harnessDisplayName(own), "Claude Code");
    assert.equal(harnessDisplayName(work), "Claude Code · Work");
    assert.equal(harnessDisplayName(second), "Claude Code 2");
  });

  test("model names read the same across catalogs", () => {
    // DeepSeek Harness names one model by its id and the rest with hyphens; OpenCode's catalog spaces them.
    assert.equal(tidy("deepseek-v4-flash"), "DeepSeek V4 Flash");
    assert.equal(tidy("DeepSeek-V4.1-Flash"), "DeepSeek V4.1 Flash");
    assert.equal(tidy("MiMo-V2.6-Pro"), "MiMo V2.6 Pro");
    assert.equal(tidy("LongCat-2.0"), "LongCat 2.0");
    assert.equal(tidy("Hy4 preview"), "Hy4 Preview");
    // Labs that write their version on keep it.
    assert.equal(tidy("GLM-5.3-Flash"), "GLM-5.3 Flash");
    assert.equal(tidy("GPT-6.1-Sol"), "GPT-6.1 Sol");
    assert.equal(tidy("GPT-OSS 120B (Medium)"), "GPT-OSS 120B (Medium)");
    // Cursor pads some names with doubled and zero-width spaces.
    assert.equal(tidy("Grok 4.7  Low Fast\u200b\u200b"), "Grok 4.7 Low Fast");
    assert.equal(tidy("Default (recommended)"), "Default (recommended)");
    // A second key's name is the user's own.
    assert.equal(tidy("Kimi-K3 · my work key"), "Kimi K3 · my work key");
  });
});

describe("experiment lineage", () => {
  const experiment = (id: string, createdAt: number, parentExperimentId: string | null = null, chatSessionId: string | null = "session-a", title: string | null = "Change " + id): Experiment => ({
    id,
    projectId: "project",
    parentExperimentId,
    slug: id,
    branchName: "orx/" + id,
    title,
    description: "Detail " + id,
    runCommand: "true",
    agentStatus: "idle",
    createdAt,
    updatedAt: createdAt,
    chatSessionId,
    archived: false,
  });

  const run = (id: string, experimentId: string, createdAt: number, commitSha: string | null, status: RunStatus = "done"): Run => ({
    id,
    experimentId,
    projectId: "project",
    status,
    commitSha,
    createdAt,
    updatedAt: createdAt,
    contact: null,
    cancelling: false,
    lostReason: null,
    host: null,
  });

  /** One chapter holding every node, as the "none" grouping produces. */
  const chapter = (experiments: Experiment[], runs: Run[] = []) => groupHistory(buildHistoryNodes(experiments, runs), "none", () => undefined)[0];

  /** Rows as [kind, experiment id, lane] so a whole layout reads in one assertion. */
  const shape = (rows: HistoryRow[]) => rows.map((row) => [row.kind, row.kind === "collapsed" ? row.head.id : row.node.id, row.lane]);

  const allDone = (ids: string[]) => ids.map((id, index) => run("run-" + id, id, 100 + index, "abc1234"));

  describe("splitExperimentTitle", () => {
    test("separates a leading experiment code from a sentence-case label", () => {
      const cases: [string, ReturnType<typeof splitExperimentTitle>][] = [
        ["D2: re-score C2 at higher n", { code: "D2", label: "Re-score C2 at higher n" }],
        ["A: 200 iterations", { code: "A", label: "200 iterations" }],
        ["G3-probe: does a pool help?", { code: "G3", label: "Probe: does a pool help?" }],
        ["I6 probe: a vocabulary", { code: "I6", label: "Probe: a vocabulary" }],
        ["Ablation E: random routing", { code: null, label: "Ablation E: random routing" }],
        ["PPO baseline (small model)", { code: null, label: "PPO baseline (small model)" }],
      ];

      const parsed = cases.map(([title]) => splitExperimentTitle(experiment("x", 1, null, null, title)));

      assert.deepEqual(parsed, cases.map(([, expected]) => expected));
    });

    test("falls back to the slug when there is no title or description", () => {
      const bare = { ...experiment("bare-slug", 1, null, null, null), description: null };

      assert.deepEqual(splitExperimentTitle(bare), { code: null, label: "Bare-slug" });
    });
  });

  describe("buildHistoryNodes", () => {
    test("orders attempts oldest first and takes the status from the latest", () => {
      const nodes = buildHistoryNodes(
        [experiment("root", 1), experiment("child", 2, "root")],
        [run("late", "child", 30, "bbb", "failed"), run("early", "child", 10, "aaa", "done")],
      );
      const child = nodes.find((node) => node.id === "child");
      assert.ok(child);

      assert.deepEqual(
        {
          runs: child.runs.map((attempt) => attempt.id),
          status: child.status,
          parent: child.parent?.id,
          rootStatus: nodes[0].status,
        },
        { runs: ["early", "late"], status: "failed", parent: "root", rootStatus: "none" },
      );
    });

    test("draws a run that is last seen, or waiting on a cancel, as stale rather than running", () => {
      const status = (extra: Partial<Run>) => buildHistoryNodes([experiment("e", 1)], [{ ...run("r", "e", 10, "aaa", "running"), ...extra }])[0].status;
      assert.equal(status({}), "running");
      assert.equal(status({ cancelling: true }), "running");
      assert.equal(status({ contact: { type: "unreachable", since: 1, cause: "offline" } }), "stale");
      assert.equal(status({ status: "submitting", cancelling: true }), "stale");
      assert.equal(status({ status: "done" }), "done");
    });

    test("lays out an experiment whose parent is not in the list as a root but keeps the missing id", () => {
      const [orphan] = buildHistoryNodes([experiment("orphan", 1, "gone")], []);

      assert.deepEqual({ parent: orphan.parent, missingParentId: orphan.missingParentId }, { parent: null, missingParentId: "gone" });
    });
  });

  describe("origin and diff base", () => {
    test("names the parent for a child experiment", () => {
      const [, child] = buildHistoryNodes([experiment("root", 1, null, "session-a", "A: baseline"), experiment("child", 2, "root")], []);

      assert.deepEqual({ origin: originOf(child), base: diffBaseOf(child, "trunk") }, { origin: "from A", base: "A" });
    });

    test("compares a starting point with the project's baseline branch", () => {
      const [root] = buildHistoryNodes([experiment("root", 1)], []);

      assert.deepEqual({ origin: originOf(root), base: diffBaseOf(root, "trunk") }, { origin: "starting point", base: "trunk" });
    });

    test("offers no diff base when the recorded parent is missing", () => {
      const [orphan] = buildHistoryNodes([experiment("orphan", 1, "gone")], []);

      assert.deepEqual({ origin: originOf(orphan), base: diffBaseOf(orphan, "trunk") }, { origin: "from a missing experiment", base: null });
    });
  });

  describe("groupHistory", () => {
    const nodes = buildHistoryNodes(
      [
        experiment("late-task", 5, null, "session-b"),
        experiment("loose", 1, null, null),
        experiment("early-task", 2, null, "session-a"),
        experiment("deleted-chat", 3, null, "session-gone"),
      ],
      [],
    );
    const titles = new Map([
      ["session-a", "Reproduce the paper"],
      ["session-b", "Resume handoff work"],
    ]);

    test("makes one chapter per agent task, oldest first, with loose experiments last", () => {
      const chapters = groupHistory(nodes, "task", (task) => titles.get(task));

      assert.deepEqual(chapters.map((group) => [group.title, group.nodes.map((node) => node.id)]), [
        ["Reproduce the paper", ["early-task"]],
        ["Untitled task", ["deleted-chat"]],
        ["Resume handoff work", ["late-task"]],
        ["Not in a task", ["loose"]],
      ]);
    });

    test("groups by lineage root and names the chapter after the root", () => {
      const tree = buildHistoryNodes(
        [experiment("r", 1, null, null, "C1: reproduce"), experiment("k", 2, "r", null), experiment("solo", 3)],
        [],
      );

      const chapters = groupHistory(tree, "lineage", () => undefined);

      assert.deepEqual(chapters.map((group) => [group.title, group.nodes.map((node) => node.id)]), [
        ["C1 · Reproduce", ["r", "k"]],
        ["Change solo", ["solo"]],
      ]);
    });
  });

  describe("layoutLineage", () => {
    test("lists side branches before the continuing child, which keeps its parent's lane", () => {
      const group = chapter([
        experiment("p", 1),
        experiment("side", 2, "p"),
        experiment("main", 3, "p"),
        experiment("main-2", 4, "main"),
      ]);

      assert.deepEqual(shape(layoutLineage(group)), [
        ["experiment", "p", 0],
        ["experiment", "side", 1],
        ["experiment", "main", 0],
        ["experiment", "main-2", 0],
      ]);
    });

    test("keeps a six-way fork of leaves to two lanes", () => {
      const leaves = ["a", "b", "c", "d", "e", "f"].map((id, index) => experiment(id, 2 + index, "p"));

      const rows = layoutLineage(chapter([experiment("p", 1), ...leaves]));

      assert.equal(laneCount(rows), 2);
    });

    test("continues through the child that forks, so a plain chain moves aside instead of a third lane", () => {
      const group = chapter([
        experiment("p", 1),
        experiment("forks", 2, "p"),
        experiment("forks-a", 3, "forks"),
        experiment("forks-b", 4, "forks"),
        experiment("chain", 5, "p"),
        experiment("chain-2", 6, "chain"),
        experiment("chain-3", 7, "chain-2"),
      ]);

      assert.deepEqual(shape(layoutLineage(group)), [
        ["experiment", "p", 0],
        ["experiment", "chain", 1],
        ["experiment", "chain-2", 1],
        ["experiment", "chain-3", 1],
        ["experiment", "forks", 0],
        ["experiment", "forks-a", 1],
        ["experiment", "forks-b", 0],
      ]);
    });

    test("opens a third lane only when both branches of a fork fork again", () => {
      const group = chapter([
        experiment("p", 1),
        experiment("x", 2, "p"),
        experiment("xa", 3, "x"),
        experiment("xb", 4, "x"),
        experiment("y", 5, "p"),
        experiment("ya", 6, "y"),
        experiment("yb", 7, "y"),
      ]);

      assert.deepEqual(shape(layoutLineage(group)), [
        ["experiment", "p", 0],
        ["experiment", "x", 1],
        ["experiment", "xa", 2],
        ["experiment", "xb", 1],
        ["experiment", "y", 0],
        ["experiment", "ya", 1],
        ["experiment", "yb", 0],
      ]);
    });

    test("precedes an experiment whose parent is in another chapter with a lead-in", () => {
      const nodes = buildHistoryNodes([experiment("base", 1, null, "a"), experiment("next", 2, "base", "b")], []);
      const [, second] = groupHistory(nodes, "task", () => undefined);

      const rows = layoutLineage(second);

      assert.deepEqual(rows.map((row) => (row.kind === "lead-in" ? ["lead-in", row.from.id] : [row.kind, row.lane])), [
        ["lead-in", "base"],
        ["experiment", 0],
      ]);
    });

    describe("collapsing finished side branches", () => {
      const ids = ["side", "side-2", "side-3", "side-4"];
      const tree = [
        experiment("p", 1),
        experiment("side", 2, "p"),
        experiment("side-2", 3, "side"),
        experiment("side-3", 4, "side-2"),
        experiment("side-4", 5, "side-3"),
        experiment("main", 6, "p"),
        experiment("main-2", 7, "main"),
        experiment("main-3", 8, "main-2"),
        experiment("main-4", 9, "main-3"),
        experiment("main-5", 10, "main-4"),
      ];

      test("folds a branch of four finished experiments into one row", () => {
        const rows = layoutLineage(chapter(tree, allDone(ids)), { collapseFinished: true });

        assert.deepEqual(shape(rows).slice(0, 3), [
          ["experiment", "p", 0],
          ["collapsed", "side", 1],
          ["experiment", "main", 0],
        ]);
      });

      test("leaves a branch open while any of it has not finished successfully", () => {
        const runs = [...allDone(ids.slice(0, 3)), run("fail", "side-4", 200, "abc", "failed")];

        const rows = layoutLineage(chapter(tree, runs), { collapseFinished: true });

        assert.equal(rows.some((row) => row.kind === "collapsed"), false);
      });

      test("leaves a branch open when it holds the selection or was expanded", () => {
        const group = chapter(tree, allDone(ids));

        const kept = layoutLineage(group, { collapseFinished: true, keep: new Set(["side-3"]) });
        const expanded = layoutLineage(group, { collapseFinished: true, expanded: new Set(["side"]) });

        assert.deepEqual([kept, expanded].map((rows) => rows.some((row) => row.kind === "collapsed")), [false, false]);
      });

      test("never folds a branch shorter than four experiments", () => {
        const short = tree.filter((node) => node.id !== "side-4");

        const rows = layoutLineage(chapter(short, allDone(ids.slice(0, 3))), { collapseFinished: true });

        assert.equal(rows.some((row) => row.kind === "collapsed"), false);
      });

      test("leaves out of the fold a later experiment reached through another chapter, which starts its own root", () => {
        const handedOff = [...tree, experiment("handoff", 11, "side-4", "session-b"), experiment("resumed", 12, "handoff")];
        const nodes = buildHistoryNodes(handedOff, allDone([...ids, "handoff", "resumed"]));
        const [own] = groupHistory(nodes, "task", () => undefined);

        const rows = layoutLineage(own, { collapseFinished: true });

        assert.deepEqual(rows.map((row) => (row.kind === "collapsed" ? ["collapsed", row.hidden.map((node) => node.id)] : [row.kind, row.node.id])), [
          ["experiment", "p"],
          ["collapsed", ["side", "side-2", "side-3", "side-4"]],
          ["experiment", "main"],
          ["experiment", "main-2"],
          ["experiment", "main-3"],
          ["experiment", "main-4"],
          ["experiment", "main-5"],
          ["lead-in", "resumed"],
          ["experiment", "resumed"],
        ]);
      });
    });
  });

  describe("layoutChronological", () => {
    test("lists experiments by creation time, newest first on request", () => {
      const group = chapter([experiment("b", 2), experiment("a", 1, "b"), experiment("c", 3)]);

      assert.deepEqual([layoutChronological(group), layoutChronological(group, true)].map(shape), [
        [["experiment", "a", 0], ["experiment", "b", 0], ["experiment", "c", 0]],
        [["experiment", "c", 0], ["experiment", "b", 0], ["experiment", "a", 0]],
      ]);
    });
  });
});
