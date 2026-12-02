import assert from "node:assert/strict";
import { describe, test } from "node:test";
import { act, type ComponentProps } from "react";
import type { ChatPart, ChatToolState, TrackioMetric } from "../src/api.ts";
import { Message } from "../src/components/chat/Message.tsx";
import {
  containsShellGlob,
  orxArgsMatch,
  orxArgv,
  orxArgvFromTokens,
  parseOrxLit,
  recordedDiscoveryQueries,
  shellWords,
  shellWrapperBody,
  unwrapShellBody,
} from "../src/orxCommand.ts";
import { m } from "../src/paraglide/messages.js";
import { discoveredPapers, headlineMetric, linkedPapers, paperHeader } from "../src/researchActivity.ts";
import { activityInProgress, toolActivity } from "../src/worklog/activity.ts";
import { plain, render, serve, settle } from "./render.ts";

type ToolInput = NonNullable<ChatToolState["input"]>;
type ToolCall = ChatPart & { state: ChatToolState & { input: ToolInput } };
type PaperTitles = Record<string, { title: string; authors?: string[]; publishedAt?: number }>;

let ids = 0;
const call = (tool: string, input: ToolInput, extra: Partial<ChatToolState> = {}): ToolCall => ({
  id: `tool-${ids++}`,
  type: "tool",
  tool,
  state: { status: "completed", ...extra, input },
});
const bash = (command: string, input: ToolInput = {}) => call("Bash", { command, ...input });
const ran = (command: string, output: string) => call("Bash", { command }, { output });
const codex = (script: string, cwd = "/ws") => call("bash", { command: `/bin/zsh -lc '${script.replace(/'/g, `'"'"'`)}'`, cwd });
const text = (value: string, phase?: ChatPart["phase"]): ChatPart => ({ id: `text-${ids++}`, type: "text", text: value, ...(phase ? { phase } : {}) });
const list = (items: string[]) => new Intl.ListFormat("en", { type: "conjunction" }).format(items);

/** A row as the reader sees it. */
const row = (part: ChatPart) => {
  const activity = toolActivity(part);
  return {
    label: plain(activity.label),
    progress: plain(activity.progressLabel),
    icon: activity.icon,
    files: (activity.files ?? []).map((file) => file.path),
    more: (activity.more ?? []).map(plain),
  };
};

/** Text with bidi isolates stripped and whitespace collapsed, as a card's line reads. */
const spoken = (node: Element | null) => plain(node?.textContent).replace(/\s+/g, " ").trim();

/** Renders one finished assistant turn; `titles` answers paper lookups by id. */
async function renderTurn(parts: ChatPart[], props: Partial<ComponentProps<typeof Message>> = {}, titles: PaperTitles = {}) {
  serve((path) => {
    const paper = /^\/api\/papers\/resolve\?id=(.+)$/.exec(path)?.[1];
    if (!paper) return undefined;
    const id = decodeURIComponent(paper);
    return titles[id] ? { paper: { paperId: id, ...titles[id] } } : Response.json({ error: "unknown" }, { status: 404 });
  });
  const { container } = await render(
    <Message
      message={{ id: "msg-1", role: "assistant", parts, createdAt: 0, completedAt: 192_000 }}
      activePermissionId={null}
      forkDisabled={false}
      branchDisabled={false}
      onFork={() => {}}
      onSelectFork={() => {}}
      onRecover={() => {}}
      {...props}
    />,
  );
  await settle();
  return container;
}

async function openWork(container: HTMLElement) {
  await act(async () => { container.querySelector<HTMLElement>("[data-work-toggle]")!.click(); });
  await settle();
}

/** Opens the work log and its first tool group. */
async function openSteps(container: HTMLElement) {
  await openWork(container);
  const summary = container.querySelector<HTMLElement>(".tool-group-summary button");
  if (summary) await act(async () => { summary.click(); });
  await settle();
}

const toolRows = (container: HTMLElement) => [...container.querySelectorAll<HTMLElement>(".tool-row")];
const rowTexts = (container: HTMLElement) => toolRows(container).map((element) => plain(element.textContent));

/** A card's lines: its title, then what it says about it. */
const cardLines = (card: Element) => [...card.querySelector(":scope > .min-w-0")!.children].map(spoken);
const sourceCards = (container: HTMLElement) =>
  [...container.querySelector('section[aria-label="Sources"]')!.querySelectorAll(".paper-card")].map(cardLines);

describe("orx command parsing", () => {
  test("shell glob patterns are not literal file targets", () => {
    assert.equal(containsShellGlob(".openresearch/*.*"), true);
    assert.equal(containsShellGlob("src/file?.ts"), true);
    assert.equal(containsShellGlob("src/[ab].ts"), true);
    assert.equal(containsShellGlob("src/file.ts"), false);
  });

  test("quoted Codex argv is tokenized as a normal command", () => {
    assert.deepEqual(shellWords('"orx" "projects"'), ["orx", "projects"]);
    assert.deepEqual(
      shellWords('"orx" "discover" "embedding" "biology research agents" "--prioritize" "recency"'),
      ["orx", "discover", "embedding", "biology research agents", "--prioritize", "recency"],
    );
    assert.equal(orxArgsMatch('"orx" "projects"', "projects?"), true);
    assert.equal(orxArgsMatch('"orx" "runs" "d81084a9-589e-4c8f-9384-2c0003517216"', "runs?"), true);
    assert.equal(orxArgsMatch('which "orx" "projects"', "projects"), false);
    assert.equal(orxArgsMatch('ORX_DATA_DIR=/tmp "orx" "projects"', "projects"), true);
    assert.equal(orxArgsMatch('orx discover keyword "exp status"', "exp\\s+status"), false);
    assert.deepEqual(orxArgv('"orx" "logs" "d81084a9-589e-4c8f-9384-2c0003517216"'), ["logs", "d81084a9-589e-4c8f-9384-2c0003517216"]);
    assert.deepEqual(orxArgv('"orx" "exp" "desc" "experiment-id" "--set" "note"'), ["exp", "desc", "experiment-id", "--set", "note"]);
  });

  test("outer shell quotes do not consume quoted argv", () => {
    assert.equal(unwrapShellBody("'orx projects'"), "orx projects");
    assert.equal(unwrapShellBody('"orx" "projects"'), '"orx" "projects"');

    const decoded = unwrapShellBody(String.raw`"orx discover keyword \"Scaling Laws for Neural Language Models\" --limit 5"`);
    assert.equal(decoded, 'orx discover keyword "Scaling Laws for Neural Language Models" --limit 5');
    assert.deepEqual(parseOrxLit(decoded), { kind: "discover", source: "alphaxiv", strategy: "keyword", query: "Scaling Laws for Neural Language Models" });

    const command = unwrapShellBody('"orx" "discover" "keyword" "biology agent benchmark"');
    assert.deepEqual(parseOrxLit(command), { kind: "discover", source: "alphaxiv", strategy: "keyword", query: "biology agent benchmark" });
  });

  test("tokenization stops at shell operators", () => {
    assert.deepEqual(shellWords("orx projects && echo ignored"), ["orx", "projects"]);
    assert.deepEqual(shellWords("foo\\\nbar"), ["foobar"]);
    assert.deepEqual(shellWords("\\\n"), []);
  });

  test("double-quoted backslashes survive before ordinary characters", () => {
    const command = String.raw`orx discover keyword "C:\models\papers"`;
    assert.deepEqual(shellWords(command), ["orx", "discover", "keyword", String.raw`C:\models\papers`]);
    assert.deepEqual(parseOrxLit(command), { kind: "discover", source: "alphaxiv", strategy: "keyword", query: String.raw`C:\models\papers` });
    assert.deepEqual(shellWords(String.raw`orx discover keyword "a\\b \$x"`), ["orx", "discover", "keyword", String.raw`a\b $x`]);
  });

  test("structured argv preserves query boundaries and shell bodies", () => {
    const direct = ["env", "ORX_DATA_DIR=/tmp", "command", "/usr/local/bin/orx", "discover", "keyword", "multi word query"];
    assert.deepEqual(orxArgvFromTokens(direct), ["discover", "keyword", "multi word query"]);
    assert.deepEqual(parseOrxLit(direct), { kind: "discover", source: "alphaxiv", strategy: "keyword", query: "multi word query" });

    const body = 'orx discover openalex "protein folding" --limit 20';
    const wrappedBody = shellWrapperBody(["/bin/zsh", "-lc", body]);
    assert.equal(wrappedBody, body);
    assert.equal(shellWrapperBody(["/bin/zsh", "-c", body]), null);
    assert.deepEqual(parseOrxLit(wrappedBody!), { kind: "discover", source: "openalex", strategy: "openalex", query: "protein folding" });
  });

  test("orx text outside command position is ignored", () => {
    for (const command of [
      'echo "orx discover keyword hidden"',
      'node -e \'console.log("orx discover keyword hidden")\'',
      'printf \'{"command":"orx discover keyword hidden"}\'',
      "# orx discover keyword hidden",
    ]) {
      assert.equal(parseOrxLit(command), null, command);
    }
  });

  test("paper discovery commands expose their strategy and query", () => {
    assert.deepEqual(
      parseOrxLit('"orx" "discover" "embedding" "biology research agents" "--published-after" "2024-01-01" "--prioritize" "recency"'),
      { kind: "discover", source: "alphaxiv", strategy: "embedding", query: "biology research agents" },
    );
    assert.deepEqual(
      parseOrxLit('orx discover keyword "biology agent benchmark" --prioritize=recency'),
      { kind: "discover", source: "alphaxiv", strategy: "keyword", query: "biology agent benchmark" },
    );
    assert.deepEqual(parseOrxLit('orx discover openalex "protein folding" --limit 20'), { kind: "discover", source: "openalex", strategy: "openalex", query: "protein folding" });
    assert.deepEqual(parseOrxLit('orx discover biorxiv "single-cell atlas"'), { kind: "discover", source: "biorxiv", strategy: "biorxiv", query: "single-cell atlas" });
    assert.deepEqual(parseOrxLit('orx discover pubmed "sepsis biomarkers" --prioritize recency'), { kind: "discover", source: "pubmed", strategy: "pubmed", query: "sepsis biomarkers" });
  });

  test("discovery labels omit shell expansions but preserve literal queries", () => {
    const discoveryQuery = (command: string | string[]) => {
      const lit = parseOrxLit(command);
      assert.equal(lit?.kind, "discover", String(command));
      return lit?.kind === "discover" ? lit.query : undefined;
    };
    for (const query of ['"$q"', '"${query}"', '"papers about $topic"', '"$(cat query.txt)"', '"`cat query.txt`"']) {
      assert.equal(discoveryQuery(`orx discover embedding ${query}`), undefined, query);
    }
    assert.equal(discoveryQuery("orx discover embedding '$q'"), "$q");
    assert.equal(discoveryQuery(String.raw`orx discover embedding "\$q"`), "$q");
    assert.equal(discoveryQuery('orx discover embedding "models under $10"'), undefined);
    assert.equal(discoveryQuery(["orx", "discover", "embedding", "$q"]), "$q");
    assert.equal(discoveryQuery('orx discover embedding "protein folding"'), "protein folding");
  });

  test("batch discovery queries are confirmed by recorded output", () => {
    const command = 'for q in "AI agents" "world models"; do echo "=== $q"; orx discover embedding "$q" --limit 10; done';
    assert.deepEqual(recordedDiscoveryQueries(command, "=== AI agents\nresults\n=== world models\nresults\n=== openalex", "embedding"), ["AI agents", "world models"]);
    assert.deepEqual(recordedDiscoveryQueries(command, "=== AI agents\nresults", "embedding"), ["AI agents"]);
    assert.deepEqual(recordedDiscoveryQueries(command, "", "embedding"), []);
    assert.deepEqual(recordedDiscoveryQueries(command, "=== AI agents", "keyword"), []);
    assert.deepEqual(recordedDiscoveryQueries(command.replace('"AI agents" "world models"', '"$topics"'), "=== $topics", "embedding"), []);
    assert.deepEqual(recordedDiscoveryQueries(command.replace('"world models"', '"$topic"'), "=== AI agents\n=== expanded topic", "embedding"), ["AI agents"]);
  });

  test("paper ids route to their source: bioRxiv DOIs, PubMed ids and URLs, arXiv ids", () => {
    assert.deepEqual(parseOrxLit('"orx" "paper" "10.1101/2024.01.01.123456v2"'), { kind: "paper", source: "biorxiv", id: "10.1101/2024.01.01.123456v2" });
    for (const id of ["38308006", "PMID:38308006", "https://pubmed.ncbi.nlm.nih.gov/38308006/"]) {
      assert.deepEqual(parseOrxLit(`orx paper "${id}"`), { kind: "paper", source: "pubmed", id });
    }
    assert.equal(parseOrxLit("orx paper 2410.12345")?.source, "alphaxiv");
  });
});

describe("work log rows", () => {
  test("a sed -i edit in a compound call reads as the edit, with the rest of the call counted", () => {
    const edit = row(bash([
      "git checkout orx/600-steps",
      `sed -i '' 's/p.add_argument("--steps", type=int, default=200)/p.add_argument("--steps", type=int, default=600)/' train.py`,
      "git diff --stat",
      'git commit -am "Train for 600 steps"',
    ].join("\n"), { cwd: "/repo" }));
    assert.equal(edit.label, plain(m.activity_edited_target({ target: "train.py" })));
    assert.equal(edit.icon, "file-pen");
    assert.deepEqual(edit.files, ["/repo/train.py"]);
    assert.ok(edit.more.includes(plain(m.activity_committed({ message: "Train for 600 steps" }))), edit.more.join(" | "));
    assert.ok(edit.more.includes(plain(m.activity_switched_to({ target: "orx/600-steps" }))), edit.more.join(" | "));
  });

  test("orx run by any name it ships under reads as the orx step", () => {
    const experiment = "c4425968-59e7-41f0-8a7b-2a6b2f2b8c1e";
    const expected = plain(m.chat_panel_checked_experiment_status());
    assert.equal(row(bash(`"$ORX_BIN_DIR/OpenResearch" exp status ${experiment} 2>&1 | sed -n 6,20p`)).label, expected);
    assert.equal(row(bash(`ORX=/Applications/OpenResearch.app/Contents/MacOS/orx; $ORX exp status ${experiment}`)).label, expected);
    assert.equal(row(bash(`ORX="$ORX_BIN_DIR/OpenResearch"; "$ORX" exp status ${experiment}`)).label, expected);
    assert.equal(row(bash(`"$ORX_BIN_DIR/OpenResearch" exp run ${experiment} --backend openresearch`)).label, plain(m.chat_panel_started_an_experiment_run()));
  });

  test("a grep or tail filtering another command's output is not a step of its own", () => {
    const filtered = row(bash('uv run --locked python asr/transcribe.py parakeet-v3 2>&1 | grep -v -i "fetching\\|it/s\\]" | tail -5', { cwd: "/repo" }));
    assert.equal(filtered.label, plain(m.activity_ran_command({ command: "transcribe.py" })));
    assert.deepEqual(filtered.more, []);

    const search = row(bash('rg -n "def transcribe" speech/ | head'));
    assert.equal(search.label, plain(m.activity_searched_target_for({ target: "speech", pattern: "def transcribe" })));
  });

  test("a script written then run reads as one step, and inline Python that writes files reads as editing them", () => {
    const script = row(bash("mkdir -p /tmp/audit && cat > /tmp/audit/pair.py <<'EOF'\nimport json\nprint(json.dumps({}))\nEOF\npython3 -I /tmp/audit/pair.py"));
    assert.equal(script.label, plain(m.activity_wrote_and_ran({ target: "pair.py" })));
    assert.deepEqual(script.files, ["/tmp/audit/pair.py"]);

    const edit = row(bash("python3 - <<'EOF'\nfrom pathlib import Path\np = Path(\"review/index.html\"); t = p.read_text()\np.write_text(t.replace(\"a\", \"b\"))\nEOF", { cwd: "/repo" }));
    assert.equal(edit.label, plain(m.activity_edited_target({ target: "index.html" })));
    assert.deepEqual(edit.files, ["/repo/review/index.html"]);

    const helper = row(bash("python3 - <<'EOF'\ndef rep(p, old, new):\n    s = open(p).read(); open(p, 'w').write(s.replace(old, new))\nrep('src/a.ts', 'x', 'y')\nrep('src/b.ts', 'x', 'y')\nEOF", { cwd: "/repo" }));
    assert.equal(helper.label, plain(m.activity_edited_target({ target: list(["a.ts", "b.ts"]) })));

    const analysis = row(bash("python3 -c \"import json; print(len(json.load(open('runs.json'))))\""));
    assert.equal(analysis.label, plain(m.activity_ran_inline_script({ language: "Python" })));
  });

  test("Codex's reads through nl and sed name every file, resolved against its working directory", () => {
    const read = row(codex('nl -ba src/app.rs | sed -n "1,80p"; sed -n 1,40p src/store.rs; tail -5 /tmp/build.log'));
    const files = list(["app.rs", "store.rs", "build.log"]);
    assert.equal(read.label, plain(m.activity_read_target({ target: files })));
    assert.equal(read.progress, plain(m.activity_reading_target({ target: files })));
    assert.deepEqual(read.files, ["/ws/src/app.rs", "/ws/src/store.rs", "/tmp/build.log"]);
  });

  test("every step says what it is doing while it runs", () => {
    const steps = [
      bash("cargo test --locked"),
      bash("pnpm --dir ui exec vite build"),
      bash("git status --short"),
      bash("jj describe -m 'feat: work log'"),
      bash("gh pr checks 1203"),
      bash("curl -s https://pypi.org/pypi/numpy/json | python3 -c 'import json,sys; print(1)'"),
      bash("sleep 240"),
      bash("until [ -f done.txt ]; do sleep 5; done"),
      bash("ssh -o BatchMode=yes gpu-box nvidia-smi"),
      bash("make deploy"),
    ];
    const generic = new Set([m.activity_running(), m.activity_running_a_command(), m.activity_reading(), m.activity_searching()].map(plain));
    for (const part of steps) {
      const progress = plain(activityInProgress(toolActivity(part)).label);
      assert.ok(progress && !generic.has(progress), `${part.state.input.command} → ${progress}`);
    }
    assert.equal(row(steps[0]).progress, plain(m.activity_running_tests()));
    assert.equal(row(steps[3]).label, plain(m.activity_described_change({ message: "feat: work log" })));
    assert.equal(row(steps[9]).label, plain(m.activity_ran_command({ command: "make deploy" })));
  });

  test("a commit message given in a here-document names the commit", () => {
    const commit = row(bash("git add pyproject.toml uv.lock && git commit -q -F - <<'EOF'\nAdd librosa to the train group\n\nParakeet's feature extractor needs it.\nEOF"));
    assert.equal(commit.label, plain(m.activity_committed({ message: "Add librosa to the train group" })));
    assert.equal(commit.icon, "git-commit");
  });

  test("a variable reads as its value: one set earlier in the call, the latest of one set twice", () => {
    const query = row(bash('cd /tmp; DB="file:$HOME/Library/Application Support/Wispr Flow/flow.sqlite?immutable=1"; sqlite3 "$DB" ".tables"'));
    assert.equal(query.label, plain(m.activity_queried_target({ target: "flow.sqlite" })));
    assert.equal(query.icon, "database");

    assert.deepEqual(toolActivity(bash('R=11111111; R=22222222; orx logs "$R"')).runIds, ["22222222"]);
  });

  test("native file tools: images are viewed, a harness's saved output is not a project file, and Codex names every changed file", () => {
    assert.equal(row(call("Read", { file_path: "/tmp/shots/overlay-dark.png" })).label, plain(m.activity_viewed_target({ target: "overlay-dark.png" })));
    assert.equal(row(call("Read", { file_path: "/private/tmp/claude-501/x/tasks/b03w572v4.output" })).label, plain(m.activity_read_background_output()));

    const changes = row(call("edit", { changes: [{ path: "/ws/src/a.rs", kind: { type: "update" } }, { path: "/ws/src/b.rs", kind: { type: "update" } }] }));
    assert.equal(changes.label, plain(m.activity_edited_target({ target: "a.rs and b.rs" })));
    assert.deepEqual(changes.files, ["/ws/src/a.rs", "/ws/src/b.rs"]);
    assert.equal(row(call("edit", { changes: [{ path: "/ws/new.md", kind: { type: "add" } }] })).icon, "file-plus");
  });

  test("orx's own tools for other chats read by what they did, under every harness's name for them", () => {
    const input = { model: "claude-sonnet-5.5", title: "Public test set", task: "…" };
    const expected = plain(m.activity_delegated_to({ title: "Public test set", model: "claude-sonnet-5.5" }));
    const output = "Delegated to chat `chat_55ddda61-9abd-4520-956c-26e5997a72f1` running `opus`.";
    for (const tool of ["mcp__orx__delegate", "orx:delegate", "orx_delegate"]) {
      const activity = toolActivity(call(tool, tool.includes(":") ? { arguments: input } : input, { output }));
      assert.equal(plain(activity.label), expected, tool);
      assert.deepEqual(activity.spawnedSessionIds, ["chat_55ddda61-9abd-4520-956c-26e5997a72f1"]);
    }
    assert.equal(row(call("mcp__orx__send", { chatId: "chat_x", message: "hi" })).label, plain(m.activity_messaged_chat()));
    assert.equal(row(call("ToolSearch", { query: "select:Monitor" })).label, plain(m.activity_loaded_tools({ names: "Monitor" })));
  });

  test("a script's text never turns into commands it did not run, and hostile nesting stays bounded", () => {
    const printed = toolActivity(bash(`X='"; orx project create --name Fake; echo "'; printf '%s' "$X"`));
    assert.equal(printed.projectProposal, undefined);
    assert.notEqual(printed.kind, "project");

    const heredoc = toolActivity(bash("cat <<'A/B'\norx paper 2401.00001\nA/B"));
    assert.equal(heredoc.litCall, undefined);

    const comment = row(bash("rg TODO . # ; sed -i s/a/b/ README.md"));
    assert.equal(comment.label, plain(m.activity_searched_code_for({ pattern: "TODO" })));

    assert.doesNotThrow(() => toolActivity(bash(`echo ${'"$('.repeat(5000)}true${')"'.repeat(5000)}`)));
    const doubling = Array.from({ length: 21 }, (_, index) => index === 0 ? "v0=x" : `v${index}=$v${index - 1}$v${index - 1}`).join("; ");
    assert.ok(toolActivity(bash(`${doubling}; echo $v20`)).command!.length < 20_000);
  });

  test("each settled flag reads as its own choice", () => {
    const flags = toolActivity(bash("orx exp flag 11111111 --flag slow --keep; orx exp flag 22222222 --flag slow --stop"));
    assert.equal(plain(flags.label), plain(m.activity_kept_run_going()));
    assert.deepEqual(flags.runIds, ["11111111"]);
    assert.deepEqual(flags.more?.map(plain), [plain(m.chat_panel_requested_an_experiment_stop())]);
  });

  test("papers a loop reads through the desktop app's binary are each named", () => {
    const loop = toolActivity(bash('for p in 2401.00001 2401.00002; do /opt/OpenResearch paper "$p"; done'));
    assert.deepEqual(loop.paperIds, ["2401.00001", "2401.00002"]);
  });

  test("pipes, tees and revisions keep what each step touched", () => {
    const piped = row(bash("cat a.txt |\n  grep needle"));
    assert.equal(piped.label, plain(m.activity_read_target({ target: "a.txt" })));
    assert.deepEqual(piped.more, []);

    const report = row(bash("printf hi | tee artifacts/report.md", { cwd: "/repo" }));
    assert.equal(report.label, plain(m.activity_wrote_target({ target: "report.md" })));
    assert.deepEqual(report.files, ["/repo/artifacts/report.md"]);

    assert.equal(row(bash("cargo test 2>&1 | tee /tmp/test.log")).label, plain(m.chat_panel_ran_tests()));

    const revisions = toolActivity(bash("cd src && git show HEAD:src/lib.rs; git show HEAD~1:src/lib.rs"));
    assert.deepEqual(revisions.files?.map((file) => [file.path, file.ref]), [["src/lib.rs", "HEAD"], ["src/lib.rs", "HEAD~1"]]);
    assert.deepEqual(row(bash("cat 'a  b.txt'", { cwd: "/repo" })).files, ["/repo/a  b.txt"]);
  });

  test("steps beside the headline stay on the row: piped edits, every script written, real here-documents", () => {
    assert.match(row(bash("find . -name '*.ts' | xargs sed -i 's/a/b/g'")).label, /sed -i/);

    const written = row(bash("cat > a.py <<'EOF'\nprint(1)\nEOF\ncat > b.py <<'EOF'\nprint(2)\nEOF\npython a.py", { cwd: "/r" }));
    assert.equal(written.label, plain(m.activity_wrote_target({ target: "b.py" })));
    assert.deepEqual(written.more, [plain(m.activity_wrote_and_ran({ target: "a.py" }))]);

    const commented = row(bash("# write with <<EOF\ncat > report.md <<EOF\nhello\nEOF", { cwd: "/r" }));
    assert.equal(commented.label, plain(m.activity_wrote_target({ target: "report.md" })));
  });

  test("a call the work log trips on still shows its command", (t) => {
    const errors = t.mock.method(console, "error", () => {});
    const tripped = bash("uv run train.py --steps 600");
    Object.defineProperty(tripped.state.input, "cwd", { enumerable: true, get() { throw new Error("unreadable"); } });
    assert.equal(row(tripped).label, plain(m.activity_ran_command({ command: "uv run train.py --steps 600" })));
    assert.equal(errors.mock.callCount(), 1);
  });

  test("a row links each file it names and counts the other steps of its call", async () => {
    const opened: string[] = [];
    const container = await renderTurn([
      text("Checking the trainer.", "commentary"),
      bash("cd /repo && sed -n 1,80p train.py; sed -n 1,40p data.py; git log --oneline | head -3; uv --version"),
      bash("cd /repo && cargo test --locked 2>&1 | tail -20"),
      text("Done.", "final_answer"),
    ], { onOpenFile: (path) => { opened.push(path); } });
    await openSteps(container);

    const read = toolRows(container).find((element) => plain(element.textContent).startsWith(plain(m.activity_read_target({ target: "train.py and data.py" }))));
    assert.ok(read, rowTexts(container).join(" | "));
    const links = [...read.querySelectorAll<HTMLElement>(".tool-target")];
    assert.deepEqual(links.map((link) => plain(link.textContent)), ["train.py", "data.py"]);
    await act(async () => { links[1].click(); });
    assert.deepEqual(opened, ["/repo/data.py"]);

    const more = read.querySelector<HTMLElement>(".tool-more-steps")!;
    assert.match(plain(more.textContent), new RegExp(`^\\${plain(m.activity_more_steps({ count: "2" }))}`));
    assert.equal(more.tabIndex, 0, "keyboard users can reach the list");
    assert.ok(plain(more.getAttribute("aria-label")).includes(plain(m.activity_read_vcs_history({ tool: "Git" }))));
    assert.match(plain(container.querySelector(".tool-group-summary")?.textContent), /^Ran tests and read 2 files/);
  });

  test("a work log that fails to draw shows each call as it was typed", async (t) => {
    t.mock.method(console, "error", () => {});
    const report = call("Write", { file_path: "/repo/artifacts/report.md" });
    Object.defineProperty(report.state.input, "content", { enumerable: false, get() { throw new Error("unreadable"); } });
    const container = await renderTurn([
      text("Writing it up.", "commentary"),
      codex("uv run train.py --steps 600"),
      report,
      text("Done.", "final_answer"),
    ]);
    await openSteps(container);

    assert.deepEqual(rowTexts(container), [plain(m.activity_ran_command({ command: "uv run train.py --steps 600" })), "Write: /repo/artifacts/report.md"]);
    assert.ok(plain(container.textContent).includes("Done."));
  });

  test("a row that fails to draw reads as its plain words, and the rows beside it still link", async (t) => {
    t.mock.method(console, "error", () => {});
    const container = await renderTurn([
      text("Checking.", "commentary"),
      bash("orx exp status c4425968-59e7-41f0-8a7b-2a6b2f2b8c1e"),
      bash("cd /repo && sed -n 1,80p train.py"),
      text("Done.", "final_answer"),
    ], { onOpenFile: () => {}, experimentName: () => { throw new Error("unreadable"); }, onOpenExperiment: () => {} });
    await openSteps(container);

    const rows = toolRows(container);
    const status = rows.find((element) => plain(element.textContent) === plain(m.chat_panel_checked_experiment_status()));
    assert.ok(status, rowTexts(container).join(" | "));
    assert.equal(status.querySelector("button"), null);
    const read = rows.find((element) => plain(element.textContent) === plain(m.activity_read_target({ target: "train.py" })));
    assert.ok(read?.querySelector(".tool-target"), rowTexts(container).join(" | "));
  });

  test("a call that settles several flags or writes several reports keeps each one", async () => {
    const change = (path: string) => ({ path, kind: { type: "add" } });
    const container = await renderTurn([
      text("Settling the runs.", "commentary"),
      bash("orx exp flag 11111111 --flag slow --keep; orx exp flag 22222222 --flag slow --stop"),
      call("edit", { changes: [change("/repo/artifacts/a.md"), change("/repo/artifacts/b.md")] }),
      call("edit", { changes: [change("/repo/artifacts/c.md"), change("/repo/src/x.py")] }),
      text("Done.", "final_answer"),
    ], { onOpenFile: () => {}, runExperimentName: (id) => id === "11111111" ? "Warmup sweep" : "", onOpenRun: () => {} });
    await openSteps(container);

    const rows = rowTexts(container);
    const flags = rows.find((line) => line.startsWith(plain(m.activity_kept_experiment_going({ experiment: "Warmup sweep" }))));
    assert.ok(flags?.includes(plain(m.activity_more_steps({ count: "1" }))), rows.join(" | "));
    assert.equal(container.querySelectorAll(".report-card").length, 3);
    assert.ok(rows.some((line) => line.includes("x.py")), rows.join(" | "));
  });
});

describe("research activity", () => {
  const DISCOVERED = `[
  {
    "source": "alphaxiv",
    "id": "2305.07759",
    "title": "TinyStories: How Small Can Language Models Be\\n  and Still Speak Coherent English?",
    "abstract": "We introduce TinyStories…",
    "publicationDate": "2023-05-12T00:00:00.000Z",
    "votes": 40
  },
  {
    "source": "alphaxiv",
    "id": "2203.15556",
    "title": "Training Compute-Optimal Large Lang`;

  test("discovered papers survive output a harness cut short", () => {
    const papers = discoveredPapers([DISCOVERED]);
    assert.deepEqual(papers.get("2305.07759"), { title: "TinyStories: How Small Can Language Models Be and Still Speak Coherent English?", year: 2023 });
    assert.equal(papers.has("2203.15556"), false);
  });

  test("an OpenAlex, bioRxiv or PubMed header names the paper and its authors", () => {
    assert.deepEqual(
      paperHeader("# Scaling Laws for Neural Language Models\nJared Kaplan, Sam McCandlish, Tom Henighan\n2020-01-23 · 4000 citations\nDOI: x"),
      { title: "Scaling Laws for Neural Language Models", authors: ["Jared Kaplan", "Sam McCandlish", "Tom Henighan"], year: 2020 },
    );
    assert.deepEqual(paperHeader("# A preprint\nSmith, J.; Doe, A.\n2024-02-01 · neuroscience")?.authors, ["Smith, J.", "Doe, A."]);
    assert.equal(paperHeader("alphaXiv: https://www.alphaxiv.org/abs/2305.07759\n\n## Report"), null);
  });

  test("a run card plots validation loss before training metrics", () => {
    const metric = (name: string): TrackioMetric => ({ name, first: { step: 0, value: 3 }, last: { step: 9, value: 1 }, series: [{ step: 0, value: 3 }, { step: 9, value: 1 }] });
    assert.equal(headlineMetric([metric("train/lr"), metric("train/loss"), metric("val/bpb")])?.name, "val/bpb");
    assert.equal(headlineMetric([metric("tokens_per_sec"), metric("train/loss")])?.name, "train/loss");
    assert.equal(headlineMetric([]), null);
  });

  test("an answer's paper links name each paper once, with the pages it cites", () => {
    const answer = [
      "Tokens matter ([Chinchilla, p. 8](https://www.alphaxiv.org/pdf/2203.15556?page=8)), see also",
      "[p. 1](https://www.alphaxiv.org/pdf/2203.15556v2?page=1) and [LIMA](https://arxiv.org/abs/2305.11206).",
      "Biology: [Smith](https://doi.org/10.1101/2024.01.01.123456), [Doe](https://pubmed.ncbi.nlm.nih.gov/38012345/),",
      "[Roe](https://openalex.org/W4389). A broken link: [x](https://doi.org/10.1000/example%).",
    ].join(" ");
    assert.deepEqual(linkedPapers(answer), [
      { source: "alphaxiv", id: "2203.15556", pages: [8, 1] },
      { source: "alphaxiv", id: "2305.11206", pages: [] },
      { source: "biorxiv", id: "10.1101/2024.01.01.123456", pages: [] },
      { source: "pubmed", id: "38012345", pages: [] },
      { source: "openalex", id: "W4389", pages: [] },
    ]);
  });

  test("a literature turn reads as papers on a shelf under a closed survey of its searches", async () => {
    const container = await renderTurn([
      text("Checking the literature first.", "commentary"),
      ran('orx discover keyword "tiny stories small models"', DISCOVERED),
      ran('orx discover embedding "compute optimal training" --limit 5; orx discover keyword "Chinchilla"', "[]"),
      ran("orx paper 2305.07759", "alphaXiv: https://www.alphaxiv.org/abs/2305.07759\n\n## Report"),
      ran("orx paper 2203.15556", "alphaXiv: https://www.alphaxiv.org/abs/2203.15556\n\n## Report"),
      text("Insufficient pretraining is the leading bottleneck.", "final_answer"),
    ], {}, { "2203.15556": { title: "Training Compute-Optimal\n  Large Language Models", authors: ["Jordan Hoffmann", "Sebastian Borgeaud", "Arthur Mensch"], publishedAt: Date.UTC(2022, 2, 29) } });

    assert.match(spoken(container.querySelector("[data-work-toggle]")), /^2 papers · 3m 12s$/);
    await openWork(container);

    assert.deepEqual([...container.querySelectorAll(".paper-card")].map(cardLines), [
      ["TinyStories: How Small Can Language Models Be and Still Speak Coherent English?", "2023"],
      ["Training Compute-Optimal Large Language Models", "Hoffmann et al. · 2022"],
    ]);
    assert.equal(container.querySelector(".paper-card")?.getAttribute("href"), "https://www.alphaxiv.org/abs/2305.07759");
    assert.equal(container.querySelectorAll(".paper-card [data-part-id]").length, 2, "chat search can scroll to each paper read");
    const survey = [...container.querySelectorAll(".tool-group-summary")].map(spoken);
    assert.ok(survey.includes("Surveyed the literature · 3 searches"), survey.join(" | "));
  });

  test("code work folds into one quiet line naming the file", async () => {
    const container = await renderTurn([
      text("Looking at the trainer.", "commentary"),
      call("Read", { file_path: "/repo/base_train.py" }),
      call("Edit", { file_path: "/repo/base_train.py" }),
      text("Done.", "final_answer"),
    ]);
    assert.match(spoken(container.querySelector("[data-work-toggle]")), /^Worked for 3m 12s$/);
    await openWork(container);
    assert.equal(spoken(container.querySelector(".tool-group-summary")), "Read and edited base_train.py");
  });

  test("a report written to the artifacts directory shows as a card with its title; reading one is not writing it", async () => {
    const content = "# Nanochat bottleneck diagnosis\n\nPretraining is short.\n";
    const written = await renderTurn([
      text("Writing it up.", "commentary"),
      call("Write", { file_path: "/repo/artifacts/diagnosis.md", content }),
      text("See the report.", "final_answer"),
    ]);
    assert.match(spoken(written.querySelector("[data-work-toggle]")), /^1 report · 3m 12s$/);
    await openWork(written);
    assert.deepEqual(cardLines(written.querySelector(".report-card")!), ["Nanochat bottleneck diagnosis", "diagnosis.md · 3 lines"]);

    const read = await renderTurn([call("Read", { file_path: "/repo/artifacts/diagnosis.md" }), text("Done.", "final_answer")]);
    assert.match(spoken(read.querySelector("[data-work-toggle]")), /^Worked for /);
  });

  test("the papers an answer cites show under it, marking those the turn never read", async () => {
    const container = await renderTurn([
      text("Reading the papers.", "commentary"),
      ran("orx paper 2203.15556", "alphaXiv: https://www.alphaxiv.org/abs/2203.15556\n\n## Report"),
      text("Train longer ([Chinchilla, p. 8](https://www.alphaxiv.org/pdf/2203.15556?page=8); [p. 1](https://www.alphaxiv.org/pdf/2203.15556?page=1)). Small models can be coherent ([TinyStories](https://www.alphaxiv.org/abs/2305.07759)).", "final_answer"),
    ], {}, {
      "2203.15556": { title: "Training Compute-Optimal Large Language Models", authors: ["Jordan Hoffmann", "A B", "C D"], publishedAt: Date.UTC(2022, 2, 29) },
      "2305.07759": { title: "TinyStories", authors: ["Ronen Eldan", "Yuanzhi Li"], publishedAt: Date.UTC(2023, 4, 12) },
    });
    assert.deepEqual(sourceCards(container), [
      ["Training Compute-Optimal Large Language Models", "Hoffmann et al. · 2022 · p. 1, 8"],
      ["TinyStories", "Eldan and Li · 2023 · not read"],
    ]);
  });

  test("papers read in a shell loop each land on the shelf and count as read", async () => {
    const container = await renderTurn([
      text("Reading both.", "commentary"),
      ran('for p in 2203.15556 2305.07759; do echo "=== $p"; orx paper $p 2>&1 | head -c 6000; done', "=== 2203.15556\n…\n=== 2305.07759\n…"),
      text("See [Chinchilla](https://www.alphaxiv.org/abs/2203.15556) and [TinyStories](https://www.alphaxiv.org/abs/2305.07759).", "final_answer"),
    ], {}, { "2203.15556": { title: "Training Compute-Optimal Large Language Models" }, "2305.07759": { title: "TinyStories" } });
    assert.match(spoken(container.querySelector("[data-work-toggle]")), /^2 papers · /);
    assert.deepEqual(sourceCards(container), [
      ["Training Compute-Optimal Large Language Models", "2203.15556"],
      ["TinyStories", "2305.07759"],
    ]);
  });

  test("a paper read by URL counts as read where the answer cites it by id", async () => {
    const container = await renderTurn([
      ran("orx paper https://arxiv.org/abs/2305.07759", "alphaXiv: https://www.alphaxiv.org/abs/2305.07759\n\n## Report"),
      text("Small models can be coherent ([TinyStories](https://www.alphaxiv.org/abs/2305.07759)).", "final_answer"),
    ], {}, { "2305.07759": { title: "TinyStories" } });
    assert.deepEqual(sourceCards(container), [["TinyStories", "2305.07759"]]);
  });

  test("saving a paper to an alphaXiv folder does not count as reading it", async () => {
    const container = await renderTurn([
      call("mcp__alphaxiv__save_papers_to_folder", { paper_ids_or_urls: ["2305.07759"] }),
      text("Saved [TinyStories](https://www.alphaxiv.org/abs/2305.07759).", "final_answer"),
    ], {}, { "2305.07759": { title: "TinyStories" } });
    assert.equal(container.querySelector(".paper-shelf"), null);
    assert.deepEqual(sourceCards(container), [["TinyStories", "not read"]]);
  });

  test("loading one of orx's guides says what it prepares the agent to do", async () => {
    const container = await renderTurn([call("Skill", { skill: "orx-create" }), text("Started.", "final_answer")]);
    await openWork(container);
    assert.equal(spoken(container.querySelector(".tool-row")), "Prepared to start an experiment");
  });
});
