import assert from "node:assert/strict";
import { describe, test, type TestContext } from "node:test";
import { act } from "react";
import type { ChatPart, Project, RuntimeInfo } from "../src/api.ts";
import { OpenSharedProjectForm } from "../src/components/OpenSharedProject.tsx";
import { HfSection } from "../src/components/SettingsPage.tsx";
import { ShareProjectDialog } from "../src/components/ShareProjectDialog.tsx";
import { SkillsTab } from "../src/components/SkillsTab.tsx";
import { StatusStrip } from "../src/components/StatusStrip.tsx";
import { Toaster } from "../src/components/ui/Toast.tsx";
import { fmtBytes, ltr } from "../src/i18n.ts";
import { m } from "../src/paraglide/messages.js";
import { assistantMessage, renderChat, userMessage } from "./chat.ts";
import { click, clients, find, render, renderApp, serve, serveApp, settle, type } from "./render.ts";

const failure = (error: string, status = 500) => Response.json({ error }, { status });
const pending = () => new Promise<never>(() => {});

/** A reply the test sends later, with `release`. */
function held<T>() {
  let release!: (value: T) => void;
  const promise = new Promise<T>((resolve) => { release = resolve; });
  return { promise, release: (value: T) => act(async () => { release(value); }) };
}

describe("GitHub sync settings", () => {
  const gitStatus = (github: Record<string, unknown> = {}) => ({
    path: "/work/project",
    gitVersion: "2.50.0",
    initialized: true,
    baselineBranch: "main",
    currentBranch: "main",
    clean: true,
    remotes: [],
    identity: { name: null, email: null, nameSource: null, emailSource: null },
    github: { ghInstalled: true, authenticated: true, enabled: false, owner: "", repo: "", url: null, syncStatus: null, ...github },
  });
  const project = { id: "p", name: "Project" };
  type Reply = () => unknown;

  /** Opens one project's settings; each route below answers a request and records it. */
  async function gitSettings({
    git = (): unknown => gitStatus(),
    access = (): unknown => ({ canPush: true }),
    account = (): unknown => ({ login: "example-user" }),
    organizations = (): unknown => ({ organizations: ["research-org"] }),
    enabling = (): unknown => ({ project, git: gitStatus({ enabled: true }) }),
  }: Partial<Record<"git" | "access" | "account" | "organizations" | "enabling", Reply>> = {}) {
    const requests: string[] = [];
    const route = (name: string, reply: Reply) => () => {
      requests.push(name);
      return reply();
    };
    const enabled: unknown[] = [];
    serveApp({
      "GET /api/projects": () => ({ projects: [project] }),
      "GET /api/settings/projects": () => ({ githubForNewProjects: false, githubDefaultPromptSeen: true, ghInstalled: true, githubAuthenticated: true }),
      "GET /api/projects/p/git": route("git", git),
      "GET /api/github/repo-access": route("access", access),
      "GET /api/github/account": route("account", account),
      "GET /api/github/organizations": route("organizations", organizations),
      "POST /api/projects/p/github": (init) => {
        enabled.push(JSON.parse(String(init.body)));
        return enabling();
      },
    });
    await renderApp("/projects/p/settings/project");
    return {
      enabled,
      requests,
      enable: () => find<HTMLButtonElement>("button", m.repository_enable_syncing()) ?? find<HTMLButtonElement>("button", m.common_checking()),
      picker: () => document.querySelector(`[role="dialog"][aria-label="${m.settings_github_new_repository_destination()}"]`),
      owner: (name: string) => find('[role="dialog"] button', name),
      retry: () => find("button", m.app_retry()),
    };
  }
  const existing = () => gitStatus({ owner: "upstream", repo: "paper" });

  test("signed-out projects cannot enable GitHub syncing", async () => {
    const view = await gitSettings({ git: () => gitStatus({ authenticated: false }) });
    assert.ok(document.body.textContent?.includes(m.settings_page_local_only()));
    assert.ok(!view.enable());
  });

  test("a local-only project opens a destination picker without creating a repository", async () => {
    const view = await gitSettings();
    assert.ok(!view.picker());
    await click(view.enable());
    assert.ok(view.picker());
    assert.deepEqual(view.enabled, []);
  });

  test("choosing an organization enables only the selected project under that owner", async () => {
    const view = await gitSettings();
    await click(view.enable());
    assert.ok(view.owner("example-user"));
    await click(view.owner("research-org"));
    assert.deepEqual(view.enabled, [{ organization: "research-org" }]);
    assert.ok(!view.picker());
  });

  test("choosing the personal account uses the authenticated viewer", async () => {
    const view = await gitSettings();
    await click(view.enable());
    await click(view.owner("example-user"));
    assert.deepEqual(view.enabled, [{}]);
  });

  test("an existing repository resumes syncing without a destination picker", async () => {
    const view = await gitSettings({ git: () => gitStatus({ owner: "existing-org", repo: "paper" }) });
    await click(view.enable());
    assert.deepEqual(view.enabled, [{}]);
    assert.ok(!view.picker());
  });

  test("read-only or archived repositories require choosing the replacement owner", async () => {
    const view = await gitSettings({ git: existing, access: () => ({ canPush: false }) });
    await click(view.enable());
    assert.deepEqual(view.enabled, []);
    assert.ok(view.picker()?.textContent?.includes(m.settings_create_private_github_repository()));
    await click(view.owner("research-org"));
    assert.deepEqual(view.enabled, [{ organization: "research-org" }]);
  });

  test("repository access must finish loading before enabling", async () => {
    const view = await gitSettings({ git: existing, access: pending });
    assert.equal(view.enable()?.textContent?.trim(), m.common_checking());
    assert.equal(view.enable()?.disabled, true);
  });

  test("a failed repository access check disables enabling and offers retry", async () => {
    let fail = true;
    const view = await gitSettings({ git: existing, access: () => fail ? failure("GitHub unavailable") : { canPush: true } });
    assert.equal(view.enable()?.disabled, true);
    assert.ok(document.body.textContent?.includes("GitHub unavailable"));
    fail = false;
    await click(view.retry());
    assert.equal(view.requests.filter((name) => name === "access").length, 2);
    assert.equal(view.enable()?.disabled, false);
  });

  test("cached owner choices stay visible without a loading placeholder during refresh", async () => {
    let refresh = false;
    const stalled = (reply: Reply) => () => refresh ? pending() : reply();
    const view = await gitSettings({ account: stalled(() => ({ login: "example-user" })), organizations: stalled(() => ({ organizations: ["research-org"] })) });
    await click(view.enable());
    await click(view.enable());
    assert.ok(!view.picker());
    refresh = true;
    const owners = { predicate: ({ queryKey }: { queryKey: readonly unknown[] }) => queryKey[2] === "githubAccount" || queryKey[2] === "githubOrganizations" };
    await act(async () => { for (const client of clients) void client.invalidateQueries(owners); });
    await click(view.enable());
    assert.ok([...clients].some((client) => client.isFetching(owners)));
    assert.ok(!view.picker()?.querySelector('[aria-busy="true"]'));
    assert.ok(view.owner("research-org"));
  });

  test("initial discovery reserves space and a failed account lookup offers retry", async () => {
    const discovered = held<void>();
    const view = await gitSettings({
      account: () => discovered.promise.then(() => ({ login: null })),
      organizations: () => discovered.promise.then(() => ({ organizations: [] })),
    });
    await click(view.enable());
    assert.ok(view.picker()?.querySelector('[aria-busy="true"]'));

    await discovered.release();
    await settle();
    const before = view.requests.length;
    await click(find('[role="dialog"] button', m.app_retry()));
    assert.deepEqual(view.requests.slice(before).sort(), ["account", "organizations"]);
  });

  test("a repository-creation error keeps its organization and SSO guidance", async () => {
    const message = "GitHub denied repository creation in 'research-org': HTTP 403: Resource protected by organization SAML enforcement. Authorize GitHub CLI for the organization's SAML SSO, then retry.";
    const view = await gitSettings({ enabling: () => failure(message) });
    await click(view.enable());
    await click(view.owner("research-org"));
    assert.ok(document.body.textContent?.includes(message));
  });

  test("a push rejected with 403 keeps the write-access explanation", async () => {
    const view = await gitSettings({ enabling: () => failure("remote: Permission to owner/repo.git denied. The requested URL returned error: 403") });
    await click(view.enable());
    await click(view.owner("research-org"));
    assert.ok(document.body.textContent?.includes(m.settings_github_permission_error()));
    assert.ok(!document.body.textContent?.includes("requested URL returned error"));
  });
});

describe("Hugging Face namespace", () => {
  const valid = {
    configured: true, source: "openresearchEnv", maskedToken: "hf_…abcd", validationStatus: "valid",
    validationError: null, username: "ada", jobsWrite: true, sourceStaging: true, sourceStagingError: null,
  };
  const invalidNamespace = { ...valid, namespace: null, jobsWrite: null, sourceStaging: null };
  const labTeam = { name: "lab", plan: "team", canPay: true, role: "admin" };
  const pbaiTeam = { name: "pbai", plan: "team", canPay: true, role: "admin" };
  const leftLab = (choices: string) => `The token's account ada isn't lab or a member of it, so Hugging Face Jobs can't launch there. Choose one of: ${choices}.`;
  const orgButton = (name: string, plan: string) => find<HTMLButtonElement>("button", m.settings_hf_namespace_org_plan({ name: ltr(name), plan: ltr(plan) }));

  async function hfSettings(settings: { orgs?: unknown[] } & Record<string, unknown>, overrides: Parameters<typeof serveApp>[0] = {}) {
    const saved: unknown[] = [];
    serveApp({
      "GET /api/settings/hf": () => settings,
      "POST /api/settings/hf/namespace": (init) => {
        const body = JSON.parse(String(init.body)) as { namespace: string | null };
        saved.push(body);
        return {
          ...valid,
          orgs: settings.orgs ?? [],
          namespace: body.namespace ?? "ada",
          namespaceSource: body.namespace ? "syncedEnv" : null,
          namespaceError: null,
        };
      },
      ...overrides,
    });
    await render(<HfSection remote={false} />);
    await settle();
    return saved;
  }

  test("a server older than the namespace choice still shows the HF account, without a picker", async () => {
    await hfSettings(valid);
    assert.ok(find("dd", "ada"), "the account is shown");
    assert.ok(!find("dt", m.settings_hf_namespace()), "no picker without the server's organizations");
  });

  test("the picker lists the account and each organization with its plan and links its label", async () => {
    await hfSettings({
      ...valid, namespace: "lab", namespaceSource: "syncedEnv", namespaceError: null,
      orgs: [labTeam, { name: "club", plan: null, canPay: null, role: null }],
    });
    const label = find("dt", m.settings_hf_namespace());
    assert.ok(label?.id, "the label has an id for aria-labelledby");
    const trigger = orgButton("lab", "team");
    assert.ok(trigger, "the chosen organization shows its plan");
    assert.ok(trigger.getAttribute("aria-labelledby")?.includes(label.id), "the trigger is labelled by its dt");
  });

  test("a saved organization the account left can be cleared from the dialog without a false OAuth warning", async () => {
    const saved = await hfSettings({ ...invalidNamespace, namespaceSource: "syncedEnv", orgs: [], namespaceError: leftLab("ada") });
    assert.ok(find("p", "isn't lab or a member of it"), "the error says which organization");
    assert.ok(!find("p", "OAuth tokens"), "does not show the OAuth warning when jobsWrite is null due to namespaceError");
    const reset = find("button", m.settings_hf_namespace_use_personal({ name: ltr("ada") }));
    assert.ok(reset, "a way back to the personal account");
    await click(reset);
    assert.deepEqual(saved, [{ namespace: null }]);
  });

  test("an invalid saved organization with other organizations shows a placeholder instead of personal", async () => {
    const saved = await hfSettings({ ...invalidNamespace, namespaceSource: "syncedEnv", orgs: [pbaiTeam], namespaceError: leftLab("ada, pbai") });
    assert.ok(!find("p", "OAuth tokens"), "does not show the OAuth warning");
    assert.ok(!find("button", m.settings_hf_namespace_personal({ name: ltr("ada") })), "does not pretend personal is selected");
    const trigger = find("button", m.settings_hf_namespace_choose());
    assert.ok(trigger, "shows the choose placeholder");
    await act(async () => { trigger.click(); });
    const orgChoice = orgButton("pbai", "team");
    assert.ok(orgChoice, "lists member organizations");
    await click(orgChoice);
    assert.deepEqual(saved, [{ namespace: "pbai" }]);
  });

  test("an invalid namespace in the process environment hides the picker and offers no reset here", async () => {
    await hfSettings({ ...invalidNamespace, namespaceSource: "env", orgs: [pbaiTeam], namespaceError: leftLab("ada, pbai") });
    assert.ok(!find("dt", m.settings_hf_namespace()), "hides the picker while env override is invalid");
    assert.ok(!find("button", m.settings_hf_namespace_use_personal({ name: ltr("ada") })));
    assert.ok(!find("p", "OAuth tokens"), "does not show the OAuth warning");
    assert.ok(find("p", m.settings_hf_namespace_env_override()), "explains the env override");
  });

  test("Check again and namespace saves disable each other while pending", async () => {
    const initial = { ...valid, namespace: "lab", namespaceSource: "syncedEnv", namespaceError: null, orgs: [labTeam] };
    let reads = 0;
    const refreshed = held<unknown>();
    const saving = held<unknown>();
    await hfSettings(initial, {
      "GET /api/settings/hf": () => ++reads === 1 ? initial : refreshed.promise,
      "POST /api/settings/hf/namespace": () => saving.promise,
    });

    const checkAgain = find<HTMLButtonElement>("button", m.settings_check_again());
    const picker = orgButton("lab", "team");
    assert.ok(checkAgain && picker);

    await act(async () => { checkAgain.click(); });
    assert.equal(picker.disabled, true, "picker disables while Check again is pending");
    await refreshed.release(initial);
    await settle();
    assert.equal(picker.disabled, false, "picker re-enables after Check again finishes");

    await act(async () => { picker.click(); });
    const personal = find("button", m.settings_hf_namespace_personal({ name: ltr("ada") }));
    assert.ok(personal);
    await act(async () => { personal.click(); });
    assert.equal(checkAgain.disabled, true, "Check again disables while namespace save is pending");
    await saving.release({ ...initial, namespace: "ada", namespaceSource: null });
    await settle();
    assert.equal(checkAgain.disabled, false, "Check again re-enables after namespace save finishes");
  });
});

describe("OpenResearch instructions", () => {
  interface InstructionsFile { content: string; version: string; path: string }
  const file = (content: string, version: string): InstructionsFile => ({ content, version, path: "/home/me/.config/openresearch/AGENTS.md" });
  const changed = (currentVersion: string) => Response.json({ error: "changed", code: "fileChanged", currentVersion, exists: true }, { status: 409 });

  /** Serves the Skills tab, with `instructions` answering its instructions file. */
  function serveSkills(instructions: (init: RequestInit) => unknown) {
    serve((url, init) => {
      if (url === "/api/user-skills") return { skills: [] };
      if (url === "/api/latex-templates") return { templates: [] };
      if (url === "/api/settings/instructions") return instructions(init);
    });
  }
  async function skills(workspace?: Awaited<ReturnType<typeof render>>["workspace"]) {
    const view = await render(<SkillsTab />, workspace);
    await settle();
    return { ...view, editor: () => view.container.querySelector("textarea")! };
  }
  const save = () => find<HTMLButtonElement>("button", m.common_save());

  test("a save that loses to an outside edit keeps the draft and shows the newer file", async () => {
    let onDisk = file("Name runs after the idea.", "v1");
    const saves: { content: string; baseVersion: string }[] = [];
    serveSkills((init) => {
      if (init.method !== "PUT") return onDisk;
      const body = JSON.parse(String(init.body)) as { content: string; baseVersion: string };
      saves.push(body);
      if (body.baseVersion !== onDisk.version) return changed(onDisk.version);
      onDisk = file(body.content, `v${saves.length + 1}`);
      return onDisk;
    });
    const { editor } = await skills();
    assert.equal(editor().value, "Name runs after the idea.");
    assert.equal(save()?.disabled, true);

    await type(editor(), "Mine.");
    onDisk = file("Theirs.", "v9");
    await click(save());
    assert.deepEqual(saves, [{ content: "Mine.", baseVersion: "v1" }]);
    assert.equal(editor().value, "Mine.");
    assert.ok(find('[role="alert"]', m.instructions_changed())?.textContent?.includes("Theirs."));
    assert.equal(save()?.disabled, true);

    await click(find("button", m.instructions_keep_mine()));
    assert.equal(find('[role="alert"]', m.instructions_changed()), null);
    await click(save());
    assert.deepEqual(saves.at(-1), { content: "Mine.", baseVersion: "v9" });
    assert.equal(onDisk.content, "Mine.");

    await type(editor(), "");
    await click(save());
    assert.equal(onDisk.content, "", "an empty editor saves, clearing the instructions");
  });

  test("an unsaved draft survives leaving and coming back to Settings", async () => {
    serveSkills(() => file("Saved.", "v1"));
    const first = await skills();
    await type(first.editor(), "Unsaved.");
    const again = await skills(first.workspace);
    assert.equal(again.editor().value, "Unsaved.");
  });

  /** Settings with a save the test finishes after leaving, by calling the returned function. */
  async function leaveDuringSave() {
    const saved = held<InstructionsFile>();
    serveSkills((init) => init.method === "PUT" ? saved.promise : file("Saved.", "v1"));
    const first = await skills();
    await type(first.editor(), "Mine.");
    await act(async () => { save()!.click(); });
    await first.unmount();
    return { draft: first.workspace.instructionsDraft, finish: () => saved.release(file("Mine.", "v2")) };
  }

  test("a save that finishes after leaving Settings leaves no stale draft behind", async () => {
    const { draft, finish } = await leaveDuringSave();
    await finish();
    await settle();
    assert.equal(draft.current, null);
  });

  test("a slow save doesn't erase edits made after it", async () => {
    const { draft, finish } = await leaveDuringSave();
    const newer = { content: "Newer.", base: "v1" };
    draft.current = newer;
    await finish();
    await settle();
    assert.equal(draft.current, newer);
  });

  test("a conflict whose reload fails says the file couldn't be read", async () => {
    let reads = 0;
    serveSkills((init) => {
      if (init.method === "PUT") return changed("v2");
      return ++reads === 1 ? file("Saved.", "v1") : failure("Couldn't read the instructions.");
    });
    const { editor } = await skills();
    await type(editor(), "Mine.");
    await click(save());
    assert.ok(find('[role="alert"]', "Couldn't read the instructions."));
    assert.equal(editor().value, "Mine.");
  });

  /** A chat whose agent proposed an instructions change against `v1`, while the file on disk is at `onDiskVersion`. */
  async function proposed(onDiskVersion: string) {
    const proposal: ChatPart = {
      id: "instructions_1",
      type: "prompt",
      prompt: {
        kind: "instructions",
        resolved: false,
        instructionsVersion: "v1",
        diff: "diff --git a/AGENTS.md b/AGENTS.md\n--- a/AGENTS.md\n+++ b/AGENTS.md\n@@ -0,0 +1,1 @@\n+Report results in a table.\n",
      },
    };
    const chat = await renderChat("/projects/p/tasks/s", {
      transcripts: { s: [userMessage("u1", "remember to use tables"), assistantMessage("a1", [proposal], "u1")] },
      routes: {
        "GET /api/settings/instructions": () => file("", onDiskVersion),
        "POST /api/chat/sessions/s/respond": () => ({ ok: true }),
      },
    });
    await settle();
    const card = () => document.querySelector("section.instructions")!;
    return {
      card,
      button: (label: string) => [...card().querySelectorAll("button")].find((element) => element.textContent === label) ?? null,
      answers: () => chat.requests.filter(({ request }) => request === "POST /api/chat/sessions/s/respond").map(({ body }) => body),
    };
  }

  test("an instructions card shows the change and approves it", async () => {
    const view = await proposed("v1");
    assert.ok(view.card().textContent?.includes("Report results in a table."));
    await click(view.button(m.chat_instructions_approve()));
    assert.deepEqual(view.answers(), [{ promptId: "instructions_1", approve: true }]);
  });

  test("an instructions card made against an older file offers only Decline", async () => {
    const view = await proposed("v2");
    assert.ok(view.card().textContent?.includes(m.chat_instructions_stale()));
    assert.equal(view.button(m.chat_instructions_approve()), null);
    await click(view.button(m.chat_instructions_decline()));
    assert.deepEqual(view.answers(), [{ promptId: "instructions_1", approve: false }]);
  });
});

describe("shared projects", () => {
  const project = { id: "p1", name: "Tiny LM" };
  const preview = { sharedProject: { slug: "abcdefghijkl", url: "https://openresearch.sh/p/abcdefghijkl", name: "Tiny LM", byteSize: 4 << 20, publisher: "Ada" } };
  const pathStatus = { exists: false, resolvedPath: "/Users/ada/OpenResearch/tiny-lm" };
  const link = { id: "l1", slug: "abcdefghijkl", url: "https://openresearch.sh/p/abcdefghijkl", name: "Tiny LM", byteSize: 8 << 20, publishedAt: "2026-11-11T00:00:00Z" };
  const accepted = () => Response.json({ operationId: "i1" }, { status: 202 });
  const lost = () => Promise.reject(new TypeError("Load failed"));
  type Reply = () => unknown;
  type Timers = TestContext["mock"]["timers"];

  const status = (fields: Record<string, unknown>) => () => ({ phase: "downloading", bytes: 0, totalBytes: null, result: null, error: null, ...fields });
  const bytesOf = (done: number, total: number) => m.operation_bytes({ done: fmtBytes(done), total: fmtBytes(total) });
  const tick = async (timers: Timers, ms: number) => {
    await act(async () => { timers.tick(ms); });
    await settle();
  };

  /** Answers the share and open-link requests, then each of `polls` in turn; records each request. */
  function backend(routes: Record<string, Reply>, polls: Reply[]) {
    const requests: string[] = [];
    serve((path, init) => {
      const request = `${init.method ?? "GET"} ${path.split("?")[0]}`;
      requests.push(request);
      if (request === "GET /api/operations/i1") return polls.shift()?.();
      return routes[request]?.();
    });
    return requests;
  }

  /** The open-link dialog over a backend whose import answers with `importReply`, then each of `polls` in turn. */
  async function openLink({ importReply, polls = [], timers }: { importReply: Reply; polls?: Reply[]; timers?: Timers }) {
    const requests = backend({
      "GET /api/shared-projects/abcdefghijkl": () => preview,
      "GET /api/project-path/status": () => pathStatus,
      "POST /api/projects/import": importReply,
    }, polls);
    const opened: unknown[] = [];
    await render(<OpenSharedProjectForm source={{ link: "abcdefghijkl" }} onCancel={() => {}} onOpened={(result) => { opened.push(result); }} />);
    await settle();
    timers?.enable({ apis: ["setTimeout"] });
    await click(find("button", m.open_shared_submit()));
    return { opened, requests };
  }

  /** The share dialog over a backend whose publish answers with `publishReply`, then each of `polls` in turn. */
  async function publishLink({ publishReply, polls = [], timers }: { publishReply: Reply; polls?: Reply[]; timers?: Timers }) {
    const requests = backend({
      "GET /api/chat/sessions": () => ({ sessions: [] }),
      "GET /api/projects/p1/publish": () => ({ signedIn: true, sharedProject: null }),
      "POST /api/projects/p1/publish": publishReply,
    }, polls);
    const shared: Project = {
      ...project, slug: "tiny-lm", githubOwner: "", githubRepo: "", baselineBranch: "main", repoPath: "/work/tiny-lm",
      path: "/work/tiny-lm", githubEnabled: false, artifactsDir: "/work/tiny-lm/artifacts", createdAt: 1, updatedAt: 1,
    };
    const { workspace } = await render(null);
    await act(async () => workspace.dialogs.showCustomDialog({
      component: ShareProjectDialog,
      props: { project: shared, remote: false, returnFocus: { current: null } },
      onConfirm: () => {},
      onCancel: "close",
    }));
    await settle();
    timers?.enable({ apis: ["setTimeout"] });
    await click(find('[role="dialog"] button', m.share_publish()));
    return { requests };
  }

  /** The progress bar shows `label`, and is `percent` full of `bytes` or, without them, animated. */
  function assertProgress(label: string, percent: string | null, bytes?: string) {
    const bar = find("[role=progressbar]", label);
    assert.ok(bar, `no progress bar labelled ${label}`);
    assert.ok(find("[role=status]", label), `${label} is not announced`);
    assert.equal(bar.getAttribute("aria-valuenow"), percent);
    if (bytes === undefined) assert.equal(bar.textContent, label);
    else assert.ok(bar.textContent?.includes(bytes));
  }

  test("a slow download shows its progress until the project opens", async (t) => {
    const { opened } = await openLink({
      timers: t.mock.timers,
      importReply: accepted,
      polls: [
        status({ bytes: 1 << 20, totalBytes: 4 << 20 }),
        status({ phase: "unpacking", bytes: 3 << 20, totalBytes: 12 << 20 }),
        status({ phase: "opening" }),
        status({ result: { project, missingBranches: [] } }),
      ],
    });
    assertProgress(m.open_shared_downloading(), "25", bytesOf(1 << 20, 4 << 20));

    await tick(t.mock.timers, 500);
    assertProgress(m.open_shared_unpacking(), "25", bytesOf(3 << 20, 12 << 20));

    await tick(t.mock.timers, 500);
    assertProgress(m.open_shared_opening(), null);
    assert.equal(opened.length, 0);

    await tick(t.mock.timers, 500);
    assert.deepEqual(opened, [{ project, missingBranches: [] }]);
  });

  test("a download that fails says why and lets the user try again", async () => {
    await openLink({ importReply: accepted, polls: [status({ error: "This project link doesn't work; its publisher may have unpublished it." })] });
    assert.ok(find("[role=alert]", "unpublished"));
    assert.equal(find<HTMLButtonElement>("button", m.open_shared_submit())?.disabled, false);
  });

  test("an older orx up that answers with the project opens it without polling", async () => {
    const { opened, requests } = await openLink({ importReply: () => ({ project, missingBranches: ["orx/gone"] }) });
    assert.deepEqual(opened, [{ project, missingBranches: ["orx/gone"] }]);
    assert.ok(!requests.includes("GET /api/operations/i1"));
  });

  test("a poll lost to the connection asks again, since the work carries on", async (t) => {
    const { opened } = await openLink({ timers: t.mock.timers, importReply: accepted, polls: [lost, status({ result: { project, missingBranches: [] } })] });
    assert.equal(find("[role=alert]"), null);
    await tick(t.mock.timers, 1000);
    assert.deepEqual(opened, [{ project, missingBranches: [] }]);
  });

  test("polls lost to the connection give up after a few tries and say so", async (t) => {
    await openLink({ timers: t.mock.timers, importReply: accepted, polls: [lost, lost, lost, lost] });
    for (const wait of [1000, 2000, 3000]) {
      assert.equal(find("[role=alert]"), null);
      await tick(t.mock.timers, wait);
    }
    assert.ok(find("[role=alert]", m.request_connection_lost()));
    assert.equal(find<HTMLButtonElement>("button", m.open_shared_submit())?.disabled, false);
  });

  test("an operation orx up no longer knows says so instead of asking again", async () => {
    await openLink({ importReply: accepted, polls: [() => failure("This is no longer running; OpenResearch may have restarted. Try again.", 404)] });
    assert.ok(find("[role=alert]", "may have restarted"));
  });

  test("a dropped connection says OpenResearch was lost, not the browser's bare error", async () => {
    await openLink({ importReply: lost });
    assert.ok(find("[role=alert]", m.request_connection_lost()));
    assert.ok(!find("[role=alert]", "Load failed"));
  });

  test("publishing shows its upload until the link appears", async (t) => {
    await publishLink({
      timers: t.mock.timers,
      publishReply: accepted,
      polls: [
        status({ phase: "preparing" }),
        status({ phase: "uploading", bytes: 2 << 20, totalBytes: 8 << 20 }),
        status({ phase: "uploading", result: { sharedProject: link, skipped: [] } }),
      ],
    });
    assertProgress(m.share_publish_preparing(), null);

    await tick(t.mock.timers, 500);
    assertProgress(m.share_publish_uploading(), "25", bytesOf(2 << 20, 8 << 20));

    await tick(t.mock.timers, 500);
    assert.equal(find<HTMLInputElement>('[role="dialog"] input')?.value, link.url);
    assert.equal(find("[role=progressbar]"), null);
  });

  test("an older orx up that answers with the link publishes without polling", async () => {
    const { requests } = await publishLink({ publishReply: () => ({ sharedProject: link, skipped: [] }) });
    assert.equal(find<HTMLInputElement>('[role="dialog"] input')?.value, link.url);
    assert.ok(!requests.some((request) => request.startsWith("GET /api/operations/")));
  });
});

describe("plan credit resets", () => {
  const local: RuntimeInfo = { kind: "local", version: "test", buildChannel: "production" };
  const fullReset = { id: "credit-1", title: "Full reset", description: "Thanks for using Codex! You've been granted one free rate limit reset.", expiresAt: "2026-12-12T22:36:31.000Z" };
  const chatgptPro = {
    harness: "codex",
    plan: "ChatGPT Pro",
    account: "c@example.org",
    windows: [{ minutes: 10080, model: null, remainingPercent: 95, resetsAt: new Date(Date.now() + 30 * 3_600_000).toISOString() }],
    readAt: new Date().toISOString(),
    resets: { available: 1, credits: [fullReset] },
  };
  const usage = { plans: [chatgptPro], days: ["2026-11-07"], agents: [], compute: [] };
  const signedIn = { loggedIn: true, apiUrl: "https://api.example.org", user: { id: "u", firstName: "Clover", lastName: null, email: "c@example.org", alphaxivUrl: null } };

  const usageTrigger = () => [...document.querySelectorAll<HTMLElement>("button")].find((button) => button.getAttribute("aria-label")?.includes(m.usage_on({ machine: m.projects_local() }))) ?? null;
  const confirmDialog = () => [...document.querySelectorAll('[role="dialog"]')].find((dialog) => dialog.textContent?.includes(m.usage_reset_effect())) ?? null;
  const confirmButton = () => [...(confirmDialog()?.querySelectorAll("button") ?? [])].find((button) => button.textContent === m.usage_reset_confirm()) ?? null;
  const confirmReset = () => click(confirmButton());

  /** The strip, its usage panel open, with `answer()` replying to each reset; the bodies sent land in `resets`. */
  async function resetPanel(answer: () => unknown) {
    const resets: { creditId: string; attempt: string }[] = [];
    serve((path, init) => {
      const route = path.split("?")[0];
      if (route === "/api/usage") return usage;
      if (route === "/api/usage/reset") {
        resets.push(JSON.parse(String(init.body)));
        return answer();
      }
      if (route === "/api/account/openresearch") return signedIn;
      if (route === "/api/alphaxiv/folders") return [];
      if (route === "/api/harnesses") return { harnesses: [] };
      if (route === "/api/harnesses/setup/commands") return {};
    });
    await render(<><Toaster /><StatusStrip runtime={local} onDetails={() => {}} settingsOpen={false} onSettings={() => {}} /></>);
    await settle();
    await click(usageTrigger());
    return resets;
  }

  /** Opens the reset's dialog from wherever the plan's line is: a press in the dialog closes the panel behind it. */
  async function openReset() {
    const line = () => document.querySelector("[data-plan-resets]");
    if (!line()) await click(usageTrigger());
    await click(line()?.querySelector("button") ?? null);
  }

  test("a retried attempt sends the same key, so it can't spend two resets; a new attempt gets a new one", async () => {
    let answer = (): unknown => failure("Codex didn't answer within 15 seconds.", 502);
    const resets = await resetPanel(() => answer());
    await openReset();
    await confirmReset();
    assert.ok(confirmDialog(), "the failure keeps the dialog open to retry");
    answer = () => ({ outcome: "nothingToReset" });
    await confirmReset();
    assert.equal(resets.length, 2);
    assert.ok(resets[0].attempt);
    assert.equal(resets[1].attempt, resets[0].attempt);

    answer = () => ({ outcome: "reset" });
    await confirmReset();
    assert.notEqual(resets[2].attempt, resets[0].attempt, "an answered attempt is over");
    await openReset();
    await confirmReset();
    assert.equal(resets.length, 4);
    assert.notEqual(resets[3].attempt, resets[2].attempt);
  });

  test("while a reset is pending, its button can't send another", async () => {
    const answered = held<unknown>();
    const resets = await resetPanel(() => answered.promise);
    await openReset();
    await act(async () => { confirmButton()?.click(); });
    const pendingButton = confirmButton();
    assert.equal(pendingButton?.disabled, true);
    await act(async () => { pendingButton?.click(); });
    assert.equal(resets.length, 1);

    await answered.release({ outcome: "reset" });
    await settle();
    assert.equal(confirmDialog(), null);
  });
});
