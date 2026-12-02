import assert from "node:assert/strict";
import { afterEach, describe, test, type TestContext } from "node:test";
import { act } from "react";
import type { ChatMessage, ChatPart, ChatPrompt, Harness, PromptAnswer } from "../src/api.ts";
import { questionReplies } from "../src/chatRendering.ts";
import { AccountChip, LoginSession, useSignIn } from "../src/components/AccountChip.tsx";
import { AddAgentDialog, OpenCodeSignInDialog } from "../src/components/AddAgentDialog.tsx";
import { Message } from "../src/components/chat/Message.tsx";
import { AgentList } from "../src/components/SettingsPage.tsx";
import { Toaster } from "../src/components/ui/Toast.tsx";
import { m } from "../src/paraglide/messages.js";
import { assistantMessage, codex, composer, deferred, refused, renderChat, session, userMessage } from "./chat.ts";
import { model } from "./models.ts";
import { click, find, press, render, serve, serveApp, settle, type, withFakeWebSocket } from "./render.ts";

/** An installed, signed-in agent with no models; `fields` fill in the rest. */
const harness = (fields: Partial<Harness> & Pick<Harness, "id" | "name">): Harness => ({
  installed: true,
  installBroken: false,
  authenticated: true,
  authState: "ready",
  agentReady: true,
  supportsSteering: false,
  supportsCompaction: false,
  models: [],
  options: { permissionModes: [], reasoningLevels: [] },
  ...fields,
});

const dialog = () => document.querySelector('[role="dialog"]');

/** Opens the Add agent dialog through the workspace's dialog manager, as Settings does. */
async function openAddAgent() {
  const { workspace } = await render(null);
  await act(async () => workspace.dialogs.showCustomDialog({
    component: AddAgentDialog,
    props: { remote: false, onCustomAcp() {}, onEditAcp() {} },
    onConfirm() {},
    onCancel: "disable",
  }));
  await settle();
}

describe("account chip and sign-in", () => {
  const user = { id: "u", firstName: "Clover", lastName: null, email: "c@example.org", alphaxivUrl: "https://www.alphaxiv.org" as string | null };
  const signedIn = (overrides: Partial<typeof user> = {}) => ({ loggedIn: true, apiUrl: "https://api.example.org", user: { ...user, ...overrides } });
  const signedOut = { loggedIn: false, apiUrl: null, user: null };
  const outage = { failure: { kind: "offline", apiUrl: "https://api.example.org", status: null } };
  const authUrl = "https://api.alphaxiv.org/auth/oauth2/authorize?client_id=123&state=abc";
  const prompt = `Opening your browser to sign in with alphaXiv…\nIf it doesn't open, visit:\n  ${authUrl}\n`;
  const deviceUrl = "https://www.alphaxiv.org/device?user_code=ABCD-EFGH";

  /** The login sockets the page opened; a test plays the server's side on them. */
  const sockets: LoginSocket[] = [];
  class LoginSocket extends EventTarget {
    static readonly OPEN = 1;
    readonly url: string;
    readyState = 0;
    closed = false;
    readonly sent: (string | Uint8Array)[] = [];
    onopen: (() => void) | null = null;
    onmessage: ((event: { data: string | ArrayBuffer }) => void) | null = null;
    constructor(url: string | URL) {
      super();
      this.url = String(url);
      sockets.push(this);
    }
    send(data: string | Uint8Array) { this.sent.push(data); }
    close() { this.closed = true; }
  }

  afterEach(() => {
    sockets.length = 0;
    delete window.ipc;
  });

  /** A test whose page opens login sockets on `LoginSocket`. */
  const socketTest = (name: string, run: (t: TestContext) => Promise<void>) =>
    test(name, (t) => withFakeWebSocket(LoginSocket, () => run(t)));

  const output = (socket: LoginSocket, text: string) => act(async () => socket.onmessage?.({ data: new TextEncoder().encode(text).buffer }));
  const control = (socket: LoginSocket, value: unknown) => act(async () => socket.onmessage?.({ data: JSON.stringify(value) }));
  const waitForSocket = async () => {
    await act(() => new Promise<void>((resolve) => { setTimeout(resolve, 5); }));
    const socket = sockets.at(-1);
    assert.ok(socket, "the page opened a login socket");
    return socket;
  };
  const menuItems = () => [...document.querySelectorAll('[role="menuitem"]')].map((item) => item.textContent);
  const alert = () => dialog()?.querySelector('[role="alert"]') ?? null;
  const status = () => document.querySelector('[role="status"]')?.textContent;
  const setURL = (url: string) => (window as unknown as { happyDOM: { setURL(url: string): void } }).happyDOM.setURL(url);

  /** A control elsewhere on the page that starts sign-in. */
  function SignInButton() {
    const signIn = useSignIn();
    return <button onClick={(event) => signIn(false, event.currentTarget)}>Start sign-in</button>;
  }

  /** Renders the account chip against a backend reporting `account`, and alphaXiv folders unless `alphaxiv` is false. */
  async function chip(account: unknown, { alphaxiv = true, runtime = { kind: "local", version: "test", buildChannel: "production" } }: { alphaxiv?: boolean; runtime?: unknown } = {}) {
    const requests: string[] = [];
    serve((path, init) => {
      requests.push(`${init.method ?? "GET"} ${path}`);
      if (path === "/api/account/openresearch") {
        if (requests.includes("POST /api/settings/openresearch/logout")) return signedOut;
        return typeof account === "function" ? account() : account;
      }
      if (path === "/api/alphaxiv/folders") return alphaxiv ? [] : new Response("", { status: 401 });
      if (path === "/api/settings/openresearch/logout") return { ok: true };
      if (path === "/_orx/runtime") return runtime;
    });
    const { container, workspace } = await render(<><Toaster /><AccountChip onDetails={() => {}} /><SignInButton /></>);
    await settle();
    const trigger = () => container.querySelector("button")!;
    const reads = () => requests.filter((request) => request === "GET /api/account/openresearch").length;
    return { requests, reads, workspace, trigger };
  }

  /** A tab the sign-in reserved during the click, recording where it was sent. */
  function reservedTab() {
    const tab = { closed: false, sent: [] as string[], close() { tab.closed = true; }, location: { replace: (url: string) => { tab.sent.push(url); } } };
    return tab;
  }
  const stubOpen = (t: TestContext, open: () => object) => t.mock.method(window, "open", open as () => Window);
  async function session(props: { connectOnly?: boolean; tab?: ReturnType<typeof reservedTab> | null }) {
    const { connectOnly = true, tab = null } = props;
    await render(<LoginSession connectOnly={connectOnly} tab={tab as unknown as Window | null} onComplete={() => {}} onError={() => {}} />);
    return waitForSocket();
  }

  for (const linked of [true, false]) {
    socketTest(`account menu shows identity, account details and sign out; captions name ${linked ? "alphaXiv" : "OpenResearch"} as the provider`, async () => {
      const { requests, trigger } = await chip(signedIn({ alphaxivUrl: linked ? user.alphaxivUrl : null }));
      assert.match(trigger().textContent ?? "", /Clover/);
      await click(trigger());
      assert.match(document.body.textContent ?? "", new RegExp(linked ? "alphaXiv" : "OpenResearch"));
      assert.match(document.body.textContent ?? "", new RegExp(user.email));
      assert.deepEqual(menuItems(), [m.account_details(), m.settings_openresearch_sign_out()]);

      await click(find('[role="menuitem"]', m.settings_openresearch_sign_out()));
      assert.ok(!requests.includes("POST /api/settings/openresearch/logout"), "signing out asks first");
      await click(find('[role="dialog"] button', m.settings_openresearch_sign_out()));
      assert.ok(requests.includes("POST /api/settings/openresearch/logout"));
      assert.equal(trigger().textContent, m.settings_sign_in());
    });
  }

  socketTest("signed out opens the sign-in dialog; cancel rechecks the account", async () => {
    const { reads, trigger } = await chip(signedOut);
    await click(trigger());
    assert.match(dialog()?.textContent ?? "", new RegExp(m.account_sign_in_alphaxiv()));
    const socket = await waitForSocket();
    assert.equal(new URL(socket.url).pathname, "/api/settings/openresearch/login");

    const before = reads();
    await click(find('[role="dialog"] button', m.settings_page_cancel()));
    assert.equal(dialog(), null);
    assert.equal(reads(), before + 1);
  });

  socketTest("unavailable account retries instead of presenting signed out", async () => {
    let reads = 0;
    const { trigger } = await chip(() => { reads++; return outage; });
    assert.notEqual(trigger().textContent, m.settings_sign_in());
    await click(trigger());
    await click(find('[role="menuitem"]', m.settings_check_again()));
    assert.equal(reads, 2);
  });

  socketTest("account menu starts the alphaXiv-only connection when absent", async () => {
    const { trigger } = await chip(signedIn(), { alphaxiv: false });
    await click(trigger());
    await click(find('[role="menuitem"]', m.library_connect()));
    assert.match(dialog()?.textContent ?? "", new RegExp(m.library_connect()));
    assert.equal(new URL((await waitForSocket()).url).pathname, "/api/settings/alphaxiv/login");
  });

  socketTest("finished sign-in closes the dialog and brings the desktop window forward", async () => {
    const posted: string[] = [];
    window.ipc = { postMessage: (message) => { posted.push(message); } };
    let account: unknown = signedOut;
    const { reads, trigger } = await chip(() => account);
    await click(trigger());
    const socket = await waitForSocket();
    account = signedIn();
    await control(socket, { type: "complete" });
    await settle();
    assert.equal(dialog(), null);
    assert.deepEqual(posted, ["window:focus"]);
    assert.ok(reads() >= 2);
    assert.match(trigger().textContent ?? "", /Clover/);
  });

  socketTest("failed connection offers a fresh retry", async () => {
    const { trigger } = await chip(signedIn(), { alphaxiv: false });
    await click(trigger());
    await click(find('[role="menuitem"]', m.library_connect()));
    const first = await waitForSocket();
    await control(first, { type: "error", exitCode: 1 });
    assert.equal(alert()?.textContent, m.account_alphaxiv_not_connected());

    await click(find('[role="dialog"] button', m.app_retry()));
    const second = await waitForSocket();
    assert.notEqual(second, first);
    assert.equal(alert(), null);
  });

  socketTest("OpenResearch failing to reach alphaXiv asks to try again in a moment", async () => {
    const { trigger } = await chip(signedOut);
    await click(trigger());
    await control(await waitForSocket(), { type: "error", exitCode: 75 });
    assert.equal(alert()?.textContent, m.account_alphaxiv_unavailable());
  });

  socketTest("a failed alphaXiv connection shows the server's reason and offers a retry", async () => {
    const { trigger } = await chip(signedIn(), { alphaxiv: false });
    await click(trigger());
    await click(find('[role="menuitem"]', m.library_connect()));
    const reason = "The sign-in was denied on alphaXiv. Try again to sign in.";
    await control(await waitForSocket(), { type: "error", error: reason });
    assert.equal(alert()?.textContent, reason);
    assert.ok(find('[role="dialog"] button', m.app_retry()));
  });

  socketTest("an account outage hides the alphaXiv connection action even with cached identity", async () => {
    let reads = 0;
    const { trigger, workspace } = await chip(() => ++reads === 1 ? signedIn() : outage, { alphaxiv: false });
    await act(async () => workspace.queryClient.refetchQueries());
    await settle();
    await click(trigger());
    assert.ok(menuItems().includes(m.settings_check_again()));
    assert.ok(!menuItems().includes(m.library_connect()));
  });

  socketTest("sign-in started elsewhere returns focus to the control that started it", async () => {
    await chip(signedOut);
    const opener = find("button", "Start sign-in");
    await click(opener);
    await click(find('[role="dialog"] button', m.settings_page_cancel()));
    assert.equal(document.activeElement, opener);
  });

  socketTest("a code to approve sends the reserved tab to alphaXiv once and shows the code", async (t) => {
    const opened = stubOpen(t, () => ({}));
    const tab = reservedTab();
    const socket = await session({ tab });
    assert.equal(new URL(socket.url).pathname, "/api/settings/alphaxiv/login");
    await control(socket, { type: "authUrl", url: deviceUrl, code: "ABCD-EFGH" });
    await control(socket, { type: "authUrl", url: deviceUrl, code: "ABCD-EFGH" });
    assert.deepEqual(tab.sent, [deviceUrl]);
    assert.equal(opened.mock.callCount(), 0);
    assert.equal(status(), m.account_waiting_approval());
    assert.match(document.body.textContent ?? "", /ABCD-EFGH/);
    assert.equal(find("a", m.account_open_alphaxiv())?.getAttribute("href"), deviceUrl);
  });

  socketTest("without a reserved tab, a code to approve opens alphaXiv in one window", async (t) => {
    const opened = stubOpen(t, () => ({}));
    const socket = await session({});
    await control(socket, { type: "authUrl", url: deviceUrl, code: "ABCD-EFGH" });
    await control(socket, { type: "authUrl", url: deviceUrl, code: "ABCD-EFGH" });
    assert.deepEqual(opened.mock.calls.map(({ arguments: args }) => args), [[deviceUrl, "_blank"]]);
  });

  socketTest("when the server opens its own browser, a reserved tab closes and the link stays", async (t) => {
    const opened = stubOpen(t, () => ({}));
    const tab = reservedTab();
    const socket = await session({ tab });
    await control(socket, { type: "authUrl", url: authUrl, code: null });
    assert.equal(tab.closed, true);
    assert.deepEqual(tab.sent, []);
    assert.equal(opened.mock.callCount(), 0);
    assert.equal(status(), m.account_finish_browser());
    assert.equal(find("a", authUrl)?.getAttribute("href"), authUrl);
  });

  socketTest("a prompt that isn't a web page is never opened", async (t) => {
    const opened = stubOpen(t, () => ({}));
    const tab = reservedTab();
    const socket = await session({ tab });
    await control(socket, { type: "authUrl", url: "javascript:alert(1)", code: "ABCD-EFGH" });
    assert.deepEqual(tab.sent, []);
    assert.equal(opened.mock.callCount(), 0);
    assert.doesNotMatch(document.body.textContent ?? "", /ABCD-EFGH/);
  });

  socketTest("OpenResearch sign-in in this computer's browser only links the address in its output", async (t) => {
    const opened = stubOpen(t, () => ({}));
    const socket = await session({ connectOnly: false });
    assert.equal(new URL(socket.url).pathname, "/api/settings/openresearch/login");
    await output(socket, prompt);
    await output(socket, prompt);
    assert.equal(opened.mock.callCount(), 0);
    assert.equal(find("a", authUrl)?.getAttribute("href"), authUrl);
  });

  socketTest("OpenResearch sign-in answers the cursor query ConPTY waits on before printing", async () => {
    const socket = await session({ connectOnly: false });
    socket.readyState = LoginSocket.OPEN;
    await output(socket, "\x1b[6n");
    await settle();
    const replies = socket.sent.map((data) => typeof data === "string" ? data : new TextDecoder().decode(data));
    assert.match(replies.join(""), /^\x1b\[\d+;\d+R$/);
  });

  socketTest("OpenResearch sign-in widens the terminal so Windows does not wrap the URL", async (t) => {
    const opened = stubOpen(t, () => ({}));
    const socket = await session({ connectOnly: false });
    await act(async () => socket.onopen?.());
    assert.deepEqual(JSON.parse(String(socket.sent[0])), { type: "resize", cols: 1000, rows: 24 });
    await output(socket, `\x1b[?25hOpening your browser to sign in with alphaXiv…\r\n\x1b[25lIf it doesn't open, visit:\x1b[348X\r\n  ${authUrl}\x1b[5;1H\x1b[?25h`);
    assert.equal(opened.mock.callCount(), 0);
    assert.equal(find("a", authUrl)?.getAttribute("href"), authUrl);
  });

  socketTest("OpenResearch sign-in with a code sends the reserved tab to alphaXiv once and shows the code", async (t) => {
    const opened = stubOpen(t, () => ({}));
    const tab = reservedTab();
    const socket = await session({ connectOnly: false, tab });
    const approval = "https://www.alphaxiv.org/device?user_code=FSBNGVDG";
    await output(socket, "To sign in with alphaXiv, open this link on any device and approve the code FSBNGVDG:\r\n");
    await output(socket, `  ${approval}\r\n\r\n`);
    await output(socket, "\r\n");
    assert.deepEqual(tab.sent, [approval]);
    assert.equal(opened.mock.callCount(), 0);
    assert.match(document.body.textContent ?? "", /FSBNGVDG/);
    assert.equal(find("a", m.account_open_alphaxiv())?.getAttribute("href"), approval);
  });

  socketTest("a browser on another machine reserves a tab during the click and closes it on cancel", async (t) => {
    setURL("http://192.168.1.5/");
    t.after(() => setURL("http://localhost/"));
    const tab = reservedTab();
    const opened = stubOpen(t, () => tab);
    await chip(signedOut);
    await click(find("button", "Start sign-in"));
    assert.deepEqual(opened.mock.calls.map(({ arguments: args }) => args), [["/remote-launch", "_blank"]]);
    await click(find('[role="dialog"] button', m.settings_page_cancel()));
    assert.equal(tab.closed, true);
  });

  socketTest("Escape after a retry closes the tab the retry reserved", async (t) => {
    setURL("http://192.168.1.5/");
    t.after(() => setURL("http://localhost/"));
    const tabs: ReturnType<typeof reservedTab>[] = [];
    stubOpen(t, () => { tabs.push(reservedTab()); return tabs.at(-1)!; });
    const { trigger } = await chip(signedIn(), { alphaxiv: false });
    await click(trigger());
    await click(find('[role="menuitem"]', m.library_connect()));
    await control(await waitForSocket(), { type: "error", error: "Denied." });
    await click(find('[role="dialog"] button', m.app_retry()));
    await press("Escape");
    await settle();
    assert.equal(dialog(), null);
    assert.deepEqual(tabs.map((tab) => tab.closed), [true, true]);
  });

  socketTest("a laptop window on a remote workspace reserves no tab, since the laptop signs in", async (t) => {
    const opened = stubOpen(t, () => reservedTab());
    await chip(signedOut, { runtime: { kind: "ssh", version: "test", buildChannel: "stable", session: { id: "r", host: "gpu", status: "connected" } } });
    await click(find("button", "Start sign-in"));
    assert.equal(opened.mock.callCount(), 0);
  });
});

describe("agent permission and question cards", () => {
  /** Renders `part` as an assistant reply; `answer`, when given, is the user's reply that follows it. */
  async function card(part: ChatPart & { prompt: ChatPrompt }, { onRespond, answer }: { onRespond?: (answer: PromptAnswer) => Promise<boolean>; answer?: string } = {}) {
    const message: ChatMessage = { id: "msg-1", role: "assistant", parts: [part], createdAt: 0, completedAt: 1000 };
    const transcript = answer ? [message, userMessage("msg-2", answer)] : [message];
    const { container } = await render(<Message
      message={message}
      replies={questionReplies(transcript)}
      activePermissionId={part.prompt.kind === "permission" ? part.id : null}
      forkDisabled={false}
      branchDisabled={false}
      onFork={() => {}}
      onSelectFork={() => {}}
      onRecover={() => {}}
      onRespond={onRespond}
    />);
    return container;
  }

  const button = (container: Element, text: string) => [...container.querySelectorAll("button")].find((element) => element.textContent === text || element.getAttribute("aria-label") === text);

  /** Chat `s` waiting on `prompts` (`q1`, `q2`, …); the composer answers them through `respond`. */
  async function asked(prompts: Partial<ChatPrompt>[], respond: () => unknown = () => ({ ok: true })) {
    const parts: ChatPart[] = prompts.map((prompt, index) => ({ id: `q${index + 1}`, type: "prompt", prompt: { kind: "question", resolved: false, ...prompt } }));
    const chat = await renderChat("/projects/p/tasks/s", {
      sessions: [session("s"), session("other")],
      transcripts: { s: [userMessage("u1", "free some space"), assistantMessage("a1", parts, "u1")] },
      routes: { "POST /api/chat/sessions/s/respond": respond },
    });
    const box = () => document.querySelector('[data-onboarding="composer"]')!;
    return {
      /** The open question's text, or undefined once none is open. */
      question: () => box().querySelector('[role="group"] [id]')?.textContent,
      option: (label: string) => [...box().querySelectorAll<HTMLElement>("button[aria-pressed]")].find((element) => element.textContent?.startsWith(label)) ?? null,
      control: (label: string) => button(box(), label),
      leave: () => chat.navigate("/projects/p/tasks/other"),
      deliveries: () => chat.requests.filter(({ request }) => request === "POST /api/chat/sessions/s/respond").map(({ body }) => body),
    };
  }

  /** Runs `step` with timers held, then lets a single choice's delayed advance fire at once. */
  async function land(t: TestContext, step: () => Promise<void>) {
    t.mock.timers.enable({ apis: ["setTimeout"] });
    try {
      await step();
      await act(async () => { t.mock.timers.tick(250); });
    } finally {
      t.mock.timers.reset();
    }
    await settle();
  }

  test("native permission cards render exact agent labels in their original order", async () => {
    const part = { id: "permission", type: "prompt", prompt: { kind: "permission", resolved: false, header: "Inspect the file", nativeChoices: [
      { id: "opaque/reject", label: "Skip this operation", kind: "reject_once" },
      { id: "opaque/allow", label: "Allow exactly once", kind: "allow_once" },
    ] } } satisfies ChatPart & { prompt: ChatPrompt };
    const responses: PromptAnswer[] = [];
    const live = (await card(part, { onRespond: async (answer) => { responses.push(answer); return true; } })).querySelector('[role="group"]')!;
    assert.ok(live.textContent?.includes("Inspect the file"));
    assert.deepEqual([...live.querySelectorAll("button")].map((element) => element.textContent), ["Skip this operation", "Allow exactly once"]);
    await click(button(live, "Allow exactly once") ?? null);
    assert.deepEqual(responses, [{ promptId: "permission", answers: ["opaque/allow"], approve: true }]);
    assert.equal((await card({ ...part, prompt: { ...part.prompt, resolved: true } })).querySelector('[role="group"]'), null);
  });

  test("an open question turns the composer into its answer field", async () => {
    const view = await asked([{ question: "Can you free space?" }]);
    assert.equal(view.question(), "Can you free space?");
    assert.equal(composer().field().getAttribute("aria-label"), m.chat_question_your_answer());
    assert.equal(view.control(m.chat_panel_stop()), undefined);
    assert.equal(view.control(m.chat_panel_submit())?.disabled, true);
    assert.equal(view.control(m.chat_panel_send()), undefined);
    await composer().type("Yes");
    assert.equal(view.control(m.chat_panel_submit())?.disabled, false);
    const transcript = await card({ id: "q1", type: "prompt", prompt: { kind: "question", resolved: false, question: "Can you free space?" } });
    assert.equal(transcript.textContent?.includes("Can you free space?"), false);
  });

  test("answered questions show the agent question followed by one quoted answer", async () => {
    const part = { id: "question", type: "prompt", prompt: { kind: "question", question: "Can you free space?", resolved: true, note: "What is using memory?" } } satisfies ChatPart & { prompt: ChatPrompt };
    const inTranscript = await card(part, { answer: "In response to: Can you free space?\n\nWhat is using memory?" });
    assert.ok(inTranscript.textContent?.includes("Can you free space"));
    assert.equal(inTranscript.textContent?.includes("What is using memory"), false);
    const native = await card(part);
    assert.ok(native.textContent?.includes("What is using memory"));
    assert.equal((native.textContent ?? "").split("Can you free space").length - 1, 2);
  });

  test("a typed answer goes out on Enter and survives a failed delivery", async () => {
    let delivery = deferred();
    const view = await asked([{ question: "Can you free space?" }], () => { delivery = deferred(); return delivery.promise; });
    await composer().type("What is using memory?");
    assert.deepEqual(view.deliveries(), []);
    await composer().send();
    assert.deepEqual(view.deliveries(), [{ promptId: "q1", answers: [], note: "What is using memory?" }]);
    assert.equal(view.control(m.chat_panel_submit())?.disabled, true);
    assert.equal(composer().field().getAttribute("aria-readonly"), "true");
    await composer().type(" More");
    assert.equal(composer().draft, "What is using memory?");
    await delivery.resolve(Response.json({ error: "agent gone" }, { status: 409 }));
    assert.equal(composer().field().getAttribute("aria-readonly"), null);
    assert.equal(composer().draft, "What is using memory?");
    assert.equal(view.control(m.chat_panel_submit())?.disabled, false);
    await composer().send();
    await delivery.resolve({ ok: true });
    assert.equal(view.question(), undefined);
    assert.equal(composer().draft, "");
  });

  test("one choice answers a single-select question, with the note typed before it", async (t) => {
    const view = await asked([{ question: "Which one?", options: [{ label: "First" }, { label: "Second" }] }]);
    assert.equal(composer().field().getAttribute("aria-label"), m.chat_question_custom_response());
    await composer().type("but keep the logs");
    await land(t, async () => {
      await click(view.option("Second"));
      assert.equal(view.option("Second")?.getAttribute("aria-pressed"), "true");
      assert.deepEqual(view.deliveries(), [], "a choice waits a moment before it goes out");
    });
    assert.deepEqual(view.deliveries(), [{ promptId: "q1", answers: ["Second"], note: "but keep the logs" }]);
  });

  test("a multi-select question takes several choices and waits for Submit", async (t) => {
    const view = await asked([{ question: "Which ones?", multiSelect: true, options: [{ label: "First" }, { label: "Second" }, { label: "Third" }] }]);
    assert.equal(view.control(m.chat_panel_submit())?.disabled, true);
    await land(t, async () => {
      for (const label of ["First", "Third", "First", "Second"]) await click(view.option(label));
    });
    assert.deepEqual(view.deliveries(), []);
    await click(view.control(m.chat_panel_submit()) ?? null);
    assert.deepEqual(view.deliveries(), [{ promptId: "q1", answers: ["Third", "Second"] }]);
  });

  test("several questions are stepped through, revisited with Back, and delivered together", async (t) => {
    const view = await asked([
      { question: "Which one?", options: [{ label: "First" }, { label: "Second" }] },
      { question: "Which ones?", multiSelect: true, options: [{ label: "Red" }, { label: "Green" }] },
      { question: "Anything else?" },
    ]);
    assert.equal(view.control(m.chat_question_back())?.disabled, true);
    await land(t, () => click(view.option("First")));
    assert.equal(view.question(), "Which ones?");
    assert.deepEqual(view.deliveries(), []);

    await click(view.control(m.chat_question_back()) ?? null);
    assert.equal(view.question(), "Which one?");
    assert.equal(view.option("First")?.getAttribute("aria-pressed"), "true");
    await land(t, () => click(view.option("Second")));

    await click(view.option("Green"));
    await click(view.control(m.chat_question_next()) ?? null);
    assert.equal(view.question(), "Anything else?");
    assert.equal(view.control(m.chat_question_next()), undefined);
    await click(view.control(m.chat_question_skip()) ?? null);
    assert.deepEqual(view.deliveries(), [
      { promptId: "q1", answers: ["Second"] },
      { promptId: "q2", answers: ["Green"] },
      { promptId: "q3", approve: false },
    ]);
    assert.equal(view.question(), undefined);
  });

  test("a delivery that fails partway keeps the answers that did not go out", async (t) => {
    const replies = [{ ok: true }, Response.json({ error: "agent gone" }, { status: 409 }), { ok: true }];
    const view = await asked([{ question: "Which one?", options: [{ label: "First" }] }, { question: "Why?" }], () => replies.shift());
    await land(t, () => click(view.option("First")));
    await composer().type("Because");
    await composer().send();
    await settle();
    assert.equal(view.deliveries().length, 2);
    assert.equal(view.question(), "Why?");
    assert.equal(composer().draft, "Because");
    assert.equal(view.control(m.chat_question_back()), undefined);
    await composer().send();
    await settle();
    assert.deepEqual(view.deliveries().at(-1), { promptId: "q2", answers: [], note: "Because" });
  });

  test("answers on their way still go out when the chat is left", async (t) => {
    let delivery = deferred();
    const view = await asked(
      [{ question: "Which one?", options: [{ label: "First" }] }, { question: "Why?" }],
      () => { delivery = deferred(); return delivery.promise; },
    );
    await land(t, () => click(view.option("First")));
    await composer().type("Because");
    await composer().send();
    await view.leave();
    await delivery.resolve({ ok: true });
    assert.deepEqual(view.deliveries().at(-1), { promptId: "q2", answers: [], note: "Because" });
    await delivery.resolve({ ok: true });
  });

  test("number keys choose an option unless a text field has focus", async () => {
    const view = await asked([{ question: "Which ones?", multiSelect: true, options: [{ label: "First" }, { label: "Second" }] }]);
    await press("2", composer().field());
    assert.equal(view.option("Second")?.getAttribute("aria-pressed"), "false");
    await press("2", document.body);
    assert.equal(view.option("Second")?.getAttribute("aria-pressed"), "true");
    await press("3", document.body);
    await press("2", document.body, { metaKey: true });
    assert.equal(view.option("Second")?.getAttribute("aria-pressed"), "true");
  });

  test("skipped questions show their outcome while preserving historical answer text", async () => {
    const part = { id: "question", type: "prompt", prompt: { kind: "question", question: "Which color?", resolved: true, approved: false } } satisfies ChatPart & { prompt: ChatPrompt };
    const skipped = await card(part);
    assert.ok(skipped.textContent?.includes(m.chat_question_skipped()));
    assert.ok(skipped.querySelector("details > summary"));
    const historical = await card({ ...part, prompt: { ...part.prompt, note: "Previously entered answer" } });
    assert.ok(historical.textContent?.includes("Previously entered answer"));
    assert.equal(historical.textContent?.includes(m.chat_question_skipped()), false);
    const stale = await card({ ...part, prompt: { ...part.prompt, approved: undefined } });
    assert.equal(stale.textContent?.includes(m.chat_question_skipped()), false);
  });
});

describe("add agent dialog", () => {
  const opencode = harness({ id: "opencode", name: "OpenCode", version: "2.1.0" });
  const LM_STUDIO = "http://127.0.0.1:1234/v1";
  const unreachable = () => Response.json({ error: "Cannot reach the local server.", code: "unreachable" }, { status: 400 });
  const restarting = () => Response.json({ error: "OpenResearch is restarting." }, { status: 503 });
  const catalog = {
    "GET /api/harnesses": () => ({ harnesses: [opencode] }),
    "GET /api/harnesses/acp": () => [],
    "GET /api/harnesses/acp/presets": () => [],
    "GET /api/harnesses/setup/commands": () => ({}),
    "GET /api/opencode/providers": () => [],
  };

  // Timers mocked in a second test of this file never fire, so both cases share one.
  test("a sign-in rides out failed status checks, and says why once they keep failing", async (t) => {
    t.mock.timers.enable({ apis: ["setTimeout"] });
    /** Lets `ms` pass in steps, so each reply's next check is scheduled before its time comes. */
    const wait = async (ms: number) => {
      for (let passed = 0; passed < ms; passed += 500) {
        await act(async () => { t.mock.timers.tick(500); });
        await settle();
      }
    };
    /** Opens a sign-in whose status checks answer `replies` in turn, the last one from then on; returns how often it confirmed. */
    async function signIn(replies: unknown[]) {
      serveApp({
        "GET /api/opencode/sign-in/attempt": () => {
          const reply = replies.length > 1 ? replies.shift() : replies[0];
          return reply === 503 ? restarting() : reply;
        },
      });
      const { workspace } = await render(null);
      const outcome = { confirmed: 0 };
      await act(async () => workspace.dialogs.showCustomDialog({
        component: OpenCodeSignInDialog,
        props: { name: "GitHub Copilot", first: { attempt: "attempt", url: "https://github.com/login/device", mode: "auto", instructions: "" }, start: () => new Promise<never>(() => {}) },
        onConfirm: () => { outcome.confirmed++; },
        onCancel: "disable",
      }));
      return outcome;
    }

    const recovering = await signIn([503, 503, { status: "complete" }]);
    await wait(1500 + 3000 + 6000);
    assert.equal(recovering.confirmed, 1);

    const failing = await signIn([503]);
    await wait(1500 + 3000 + 6000 + 12000 + 24000);
    assert.equal(failing.confirmed, 0);
    assert.ok(find('[role="dialog"] [role="alert"]', "OpenResearch is restarting."));
    assert.ok(find('[role="dialog"] [role="alert"] button', m.app_retry()));
  });

  interface Probe { baseUrl: string; apiKey?: string }
  interface Saved { name: string; baseUrl: string }

  /** Opens the wizard on `tile` over model servers `discover` answers for; returns what each probe asked. */
  async function customEndpoint({ discover, created = true, removed = [], saved = [], machine, tile = m.local_models_custom_endpoint() }: {
    discover: (probe: Probe) => unknown;
    created?: boolean;
    removed?: string[];
    saved?: Saved[];
    machine?: unknown;
    tile?: string;
  }) {
    const probes: Probe[] = [];
    serveApp({
      ...catalog,
      ...(machine ? { "GET /api/settings/local": () => machine } : {}),
      "GET /api/local-models": () => [{ id: "orx-local-lm", name: "LM Studio", baseUrl: LM_STUDIO, hasApiKey: false, models: { qwen: 131072 } }],
      "POST /api/local-models/discover": (init) => {
        const probe = JSON.parse(String(init.body)) as Probe;
        probes.push(probe);
        return discover(probe);
      },
      "POST /api/local-models": (init) => {
        saved.push(JSON.parse(String(init.body)) as Saved);
        return { model: "orx-local-lm/qwen", created };
      },
      "DELETE /api/local-models/orx-local-lm": (_init, path) => { removed.push(path); return { ok: true }; },
    });
    await openAddAgent();
    await click(find('[role="dialog"] button', tile));
    return probes;
  }
  const field = (label: string) => find('[role="dialog"] label', label)!.querySelector("input")!;
  const findModels = () => click(find('[role="dialog"] button', m.local_models_check()));
  const dialogButton = (label: string) => find<HTMLButtonElement>('[role="dialog"] button', label);

  for (const [orx, reply] of [
    ["this orx", { error: "The server requires an API key. Enter its key and try again.", code: "needsKey" }],
    ["an orx from before the needsKey code", { error: "The server requires an API key. Enter its key and try again." }],
  ] as const) {
    test(`a server that asks for a key gets a page for it, and Back returns to the address: ${orx}`, async () => {
      const needsKey = () => Response.json(reply, { status: 400 });
      const probes = await customEndpoint({
        discover: ({ baseUrl, apiKey }) => baseUrl !== "https://models.example.org/v1" ? unreachable() : apiKey ? { models: ["qwen"] } : needsKey(),
      });
      await type(field(m.local_models_address()), "https://models.example.org/v1");
      await findModels();
      assert.ok(find('[role="dialog"]', "asks for an API key"), "the key gets its own page");
      assert.equal(document.querySelector('[role="dialog"] [role="alert"]'), null, "asking for a key is no error");

      await type(field(m.add_agent_api_key()), "sk-local");
      await findModels();
      assert.deepEqual(probes.at(-1), { baseUrl: "https://models.example.org/v1", apiKey: "sk-local" });
      assert.ok(dialogButton(m.onboarding_continue()), "the server's models are listed");

      await click(dialogButton(m.onboarding_back()));
      assert.equal(field(m.local_models_address()).value, "https://models.example.org/v1");
    });
  }

  test("model servers running on this computer are offered beside the address", async () => {
    await customEndpoint({ discover: ({ baseUrl }) => baseUrl === LM_STUDIO ? { models: ["qwen"] } : unreachable() });
    assert.equal(dialogButton("Ollama"), null, "a server that isn't running isn't offered");
    await click(dialogButton("LM Studio"));
    assert.equal(field(m.local_models_address()).value, LM_STUDIO);
    assert.equal(dialogButton(m.onboarding_continue())?.disabled, false, "its models are listed without asking again");
  });

  for (const [created, removedPaths] of [[false, []], [true, ["/api/local-models/orx-local-lm?model=qwen"]]] as const) {
    test(`cancelling after connecting ${created ? "a new model removes it" : "a model the endpoint already had keeps it"}`, async () => {
      const removed: string[] = [];
      await customEndpoint({ discover: () => ({ models: ["qwen"] }), created, removed });
      await type(field(m.local_models_address()), LM_STUDIO);
      await findModels();
      await click(dialogButton(m.onboarding_continue()));
      assert.ok(find('[role="dialog"]', m.add_agent_name_title()));
      await click(dialogButton(m.settings_page_cancel()));
      await click(dialogButton(m.add_agent_discard_close()));
      assert.deepEqual(removed, removedPaths);
    });
  }

  test("the local model guide says a server is running without models, and that it couldn't check rather than that none runs", async () => {
    const empty = () => Response.json({ error: "The server is running but has no models.", code: "noModels" }, { status: 400 });
    await customEndpoint({ tile: m.local_models_guide_name(), discover: ({ baseUrl }) => baseUrl === LM_STUDIO ? empty() : unreachable() });
    assert.ok(find('[role="dialog"]', m.local_models_guide_no_models({ name: "LM Studio" })));

    await customEndpoint({ tile: m.local_models_guide_name(), discover: restarting });
    assert.ok(find('[role="dialog"] [role="alert"]', "OpenResearch is restarting."));
    assert.ok(!find('[role="dialog"]', m.local_models_guide_none()), "an unknown check doesn't say nothing runs");
  });

  for (const [ownedBy, name] of [["omlx", "oMLX"], ["rapid-mlx", "Rapid-MLX"]]) {
    test(`a server at an address two apps share is named by who owns its models: ${name}`, async () => {
      const saved: Saved[] = [];
      await customEndpoint({ saved, discover: ({ baseUrl }) => baseUrl === "http://127.0.0.1:8000/v1" ? { models: ["qwen"], ownedBy } : unreachable() });
      for (const other of ["oMLX", "Rapid-MLX"].filter((label) => label !== name)) assert.equal(dialogButton(other), null, `${other} isn't what's running`);
      await click(dialogButton(name));
      await click(dialogButton(m.onboarding_continue()));
      assert.equal(saved[0].name, name);
    });
  }

  test("a server at that address from another app is offered as a custom endpoint", async () => {
    const saved: Saved[] = [];
    await customEndpoint({ saved, discover: ({ baseUrl }) => baseUrl === "http://127.0.0.1:8000/v1" ? { models: ["qwen"], ownedBy: "vllm" } : unreachable() });
    await click(dialogButton(m.local_models_custom_endpoint()));
    await click(dialogButton(m.onboarding_continue()));
    assert.equal(saved[0].baseUrl, "http://127.0.0.1:8000/v1");
    assert.equal(saved[0].name, "Custom Endpoint");
  });

  test("on Apple silicon the local model guide also walks through oMLX and Rapid-MLX, without recommending them", async () => {
    await customEndpoint({ tile: m.local_models_guide_name(), machine: { os: "macos", arch: "aarch64", memBytes: 32 * 2 ** 30, gpus: [] }, discover: unreachable });
    const picker = find('[role="dialog"] button[aria-haspopup="menu"]', "LM Studio");
    assert.ok(picker, "LM Studio is still the default");
    await click(picker);
    await click(find("button", "Rapid-MLX"));
    assert.ok(find('[role="dialog"] code', "brew install rapid-mlx"));
  });

  test("a provider from OpenCode's list that takes a key links to where to get one", async () => {
    serveApp({
      ...catalog,
      "GET /api/local-models": () => [],
      "GET /api/opencode/integrations": () => [{ id: "groq", name: "Groq", methods: [{ type: "key" }], connected: false }],
    });
    await openAddAgent();
    await click(dialogButton(m.add_agent_more()));
    await click(dialogButton("Groq"));
    assert.ok(find('[role="dialog"] label', m.provider_key_label({ name: "Groq" })));
    assert.equal(find('[role="dialog"] a', m.provider_key_get())?.getAttribute("href"), "https://console.groq.com/keys");
  });
});

describe("agent catalog refresh", () => {
  const ready = harness({ id: "codex", name: "Codex", version: "0.164.0", models: [model("gpt-6.1-sol", "GPT-6.1 Sol")] });
  type Resolve = (reply: unknown) => void;
  const failure = (error: string, status: number) => Response.json({ error }, { status });

  /** A refresh the test answers later; `answers` holds each pending one's resolver in order. */
  const held = (answers: Resolve[]) => () => new Promise<unknown>((resolve) => { answers.push(resolve); });
  const answer = async (resolve: Resolve | undefined, reply: unknown) => {
    assert.ok(resolve, "the refresh was requested");
    await act(async () => { resolve(reply); });
    await settle();
  };

  async function agents(refresh: () => unknown, { catalog = (): unknown => ({ harnesses: [ready] }), remote = false } = {}) {
    const requests: string[] = [];
    serveApp({
      "GET /api/harnesses": (_init, path) => {
        requests.push(path);
        return path.includes("refresh=1") ? refresh() : catalog();
      },
      "GET /api/harnesses/setup/commands": () => ({}),
      "GET /api/harnesses/acp": () => [],
      "GET /api/harnesses/acp/presets": () => [],
      "GET /api/opencode/providers": () => [],
      "GET /api/local-models": () => [],
    });
    const { workspace } = await render(<AgentList remote={remote} />);
    await settle();
    return { workspace, requests };
  }
  const refreshButton = () => find<HTMLButtonElement>("button", m.settings_page_refresh());
  const status = () => find('[role="status"]')?.textContent?.trim() ?? "";

  test("Refresh announces a check and its completion even when the catalog is unchanged", async () => {
    const answers: Resolve[] = [];
    const { requests } = await agents(held(answers));
    const refresh = refreshButton()!;
    assert.equal(status(), "");

    await click(refresh);
    assert.ok(refresh.disabled);
    assert.ok(find('[role="status"]', m.common_checking()));
    assert.ok(requests.at(-1)?.includes("refresh=1"));
    assert.ok(requests.at(-1)?.includes("retry=1"));

    await answer(answers[0], { harnesses: [ready] });
    assert.equal(refresh.disabled, false);
    assert.ok(status(), "an unchanged catalog still has a visible result");
    assert.ok(!status().includes(m.common_checking()));
    assert.ok(!find('[role="alert"]'));
  });

  test("a double-click starts one agent check", async () => {
    const answers: Resolve[] = [];
    const { requests } = await agents(held(answers));
    const refresh = refreshButton()!;
    await act(async () => { refresh.click(); refresh.click(); });
    await settle();
    const checks = requests.filter((path) => path.includes("refresh=1")).length;
    await act(async () => { for (const resolve of answers) resolve({ harnesses: [ready] }); });
    await settle();
    assert.equal(checks, 1);
  });

  test("a failed Refresh explains the failure beside the last catalog and can be retried", async () => {
    const message = "OpenResearch is restarting. Try again.";
    const answers: Resolve[] = [];
    let calls = 0;
    const { workspace } = await agents(() => ++calls === 2 ? held(answers)() : { harnesses: [ready] });

    await click(refreshButton());
    assert.ok(find('[role="status"]', m.harness_refresh_complete()));

    await click(refreshButton());
    assert.ok(find('[role="status"]', m.common_checking()));
    assert.ok(!find('[role="status"]', m.harness_refresh_complete()));

    await answer(answers[0], failure(message, 503));
    assert.ok(find('[role="alert"]', message));
    assert.deepEqual(workspace.queryClient.getQueryData(workspace.queries.getHarnessesQuery().queryKey), [ready]);
    assert.equal(status(), "");

    await click(refreshButton());
    assert.ok(!find('[role="alert"]'));
    assert.ok(find('[role="status"]', m.harness_refresh_complete()));
  });

  test("Retry announces completion after recovering from a failed catalog load", async () => {
    const message = "Could not load the agent catalog.";
    await agents(() => ({ harnesses: [ready] }), { catalog: () => failure(message, 503) });
    assert.ok(find('[role="alert"]', message));
    assert.ok(!refreshButton());

    const retry = find("button", m.app_retry());
    await click(retry);
    assert.ok(!find('[role="alert"]'));
    assert.equal(refreshButton(), retry);
    assert.ok(find('[role="status"]', m.harness_refresh_complete()));
  });

  test("a failed Retry shows only the current error after a failed catalog load", async () => {
    const catalogError = "Could not load the agent catalog.";
    const retryError = "The agent check failed.";
    await agents(() => failure(retryError, 500), { catalog: () => failure(catalogError, 503) });
    assert.ok(find('[role="alert"]', catalogError));

    await click(find("button", m.app_retry()));
    assert.deepEqual([...document.querySelectorAll('[role="alert"]')].map((alert) => alert.textContent), [retryError]);
  });

  test("Retry keeps its error if the catalog recovers while it is pending", async () => {
    const answers: Resolve[] = [];
    let loaded = false;
    const { workspace } = await agents(held(answers), {
      catalog: () => loaded ? { harnesses: [ready] } : failure("Could not load the agent catalog.", 503),
    });
    await click(find("button", m.app_retry()));

    loaded = true;
    await act(async () => { await workspace.queries.readHarnesses(); });
    await settle();
    assert.ok(find('[role="status"]', m.common_checking()));

    await answer(answers[0], failure("The agent check failed.", 500));
    assert.ok(find('[role="alert"]', "The agent check failed."));
  });

  test("Add agent can Refresh and show its own error while Settings is checking", async () => {
    const missing = { ...ready, installed: false, agentReady: false, models: [] };
    const answers: Resolve[] = [];
    await agents(held(answers), { remote: true, catalog: () => ({ harnesses: [missing] }) });
    const settingsRefresh = refreshButton()!;
    await click(settingsRefresh);
    await click(find("button", m.harness_add()));
    await click(find('[role="dialog"] button', "OpenAI Codex"));
    const setupRefresh = find<HTMLButtonElement>('[role="dialog"] button', m.settings_page_refresh())!;
    await click(setupRefresh);
    assert.ok(setupRefresh.disabled);

    await answer(answers[1], failure("The remote agent check failed.", 503));
    assert.ok(settingsRefresh.disabled);
    assert.ok(find('[role="dialog"] [role="alert"]', "The remote agent check failed."));

    await answer(answers[0], { harnesses: [missing] });
  });

  test("Re-check blocks Finish and keeps its result when models appear in the background", async () => {
    const cursor = { ...ready, id: "cursor", name: "Cursor", models: [] } satisfies Harness;
    const found = { harnesses: [{ ...cursor, models: ready.models }] };
    const answers: Resolve[] = [];
    let catalog: unknown = { harnesses: [cursor] };
    const { requests, workspace } = await agents(() => answers.length ? found : held(answers)(), { remote: true, catalog: () => catalog });
    await click(find("button", m.harness_add()));
    await click(find('[role="dialog"] button', "Cursor"));
    await click(find('[role="dialog"] button', m.onboarding_continue()));
    const finish = find<HTMLButtonElement>('[role="dialog"] button', m.add_agent_finish({ name: cursor.name }))!;
    await click(find('[role="dialog"] button', m.onboarding_re_check()));
    assert.ok(requests.at(-1)?.includes("harness=cursor"));
    assert.ok(finish.disabled);

    catalog = found;
    await act(async () => { await workspace.queries.readHarnesses(); });
    await settle();
    assert.ok(finish.disabled);
    assert.ok(find('[role="dialog"] [role="status"]', m.common_checking()));
    assert.ok(find('[role="dialog"]', ready.models[0].parsed.label));

    await answer(answers[0], failure("Could not check Cursor models.", 503));
    assert.ok(find('[role="dialog"] [role="alert"]', "Could not check Cursor models."));
    assert.equal(finish.disabled, false);

    await click(find('[role="dialog"] button', m.onboarding_re_check()));
    assert.ok(!find('[role="dialog"] [role="alert"]'));
    assert.ok(!find('[role="dialog"] button', m.onboarding_re_check()));
    assert.ok(find('[role="dialog"] [role="status"]', m.harness_refresh_complete()));
    assert.ok(find('[role="dialog"]', ready.models[0].parsed.label));
  });

  test("switching one provider keeps every provider's model count while the agents reload", async () => {
    const opencode = harness({
      id: "opencode", name: "OpenCode", version: "1.14.0", models: [
        model("openai/gpt-6.1-sol", "GPT-6.1 Sol"), model("openai/gpt-6.1-luna", "GPT-6.1 Luna"),
        model("openrouter/kimi-k3", "Kimi K3"), model("openrouter/glm-5.3", "GLM 5.3"), model("openrouter/qwen-4", "Qwen 4"),
        model("wandb/qwen-4", "Qwen 4"),
      ],
    });
    let reloads = 0;
    const answers: Resolve[] = [];
    serveApp({
      "GET /api/harnesses": () => reloads++ === 0 ? { harnesses: [opencode] } : held(answers)(),
      "GET /api/harnesses/setup/commands": () => ({}),
      "GET /api/harnesses/acp": () => [],
      "GET /api/harnesses/acp/presets": () => [],
      "GET /api/opencode/providers": () => ["OpenAI", "OpenRouter", "Wandb"].map((name) => ({ id: name.toLowerCase(), kind: "key", name })),
      "GET /api/local-models": () => [],
    });
    await render(<AgentList remote={false} />);
    await settle();
    const toggle = (name: string) => document.querySelector<HTMLElement>(`button[aria-label="${m.settings_agent_use({ name })}"]`);
    /** The row whose switch uses `name`: the switch's nearest ancestor that names it. */
    const row = (name: string) => {
      let element = toggle(name);
      while (element && !element.textContent?.includes(name)) element = element.parentElement;
      return element?.textContent ?? "";
    };
    const counts = () => {
      assert.ok(row("OpenAI").includes(m.settings_models_available({ count: 2 })), row("OpenAI"));
      assert.ok(row("OpenRouter").includes(m.settings_models_available({ count: 3 })), row("OpenRouter"));
      assert.ok(!document.body.textContent?.includes(m.common_checking()), "no row reads as checking");
    };
    counts();
    assert.ok(row("Wandb").includes(m.settings_models_available_one({ count: 1 })), row("Wandb"));

    await click(toggle("Wandb"));
    assert.equal(reloads, 2, "the switch reloads the agents");
    counts();
    assert.ok(row("Wandb").includes(m.settings_agent_off()), row("Wandb"));

    await answer(answers[0], { harnesses: [opencode] });
    counts();
  });
});

describe("switching a chat's agent", () => {
  const claude: Harness = {
    ...codex, id: "claude-code", name: "Claude Code", models: [model("opus", "Opus 5.5")],
    options: { permissionModes: [{ id: "auto", label: "Auto" }], defaultPermissionMode: "auto", planActivation: "permission", reasoningLevels: [] },
  };
  const askingPermissions = (agent: Harness): Harness => ({
    ...agent,
    options: {
      reasoningLevels: [],
      ...agent.options,
      permissionModes: [{ id: "auto", label: "Auto" }, { id: "ask", label: "Ask" }],
    },
  });
  const handoff = { harness: "claude-code", profile: null, model: "opus", serviceTier: null, permissionMode: "auto", reasoningLevel: "default" };
  const queuedTakeover = () => ({ ok: true, turn: { turnId: "ct", queued: true, existing: false } });
  const sideTab = (sessionId: string) => `?pane=${encodeURIComponent(JSON.stringify({ kind: "side", sessionId }))}`;
  const withSide = () => [session("s"), session("side", { sideParentSessionId: "s" }), session("other")];

  type Chat = Awaited<ReturnType<typeof renderChat>>;
  type Body = { agent?: { harness: string; profile: string | null; model: string; permissionMode?: string }; permissionMode?: string; mode?: string };
  const bodies = (chat: Chat, request: string) => chat.requests.filter((sent) => sent.request === request).map(({ body }) => body as Body);
  const agentSwitches = (chat: Chat) => bodies(chat, "PATCH /api/chat/sessions/s").flatMap(({ agent }) => agent ? [agent] : []);
  const pickerLabel = () => document.querySelector('[data-onboarding="model-picker"] button')?.getAttribute("aria-label") ?? "";
  const confirmTakeover = () => click([...document.querySelectorAll<HTMLElement>('[role="dialog"] button, [role="alertdialog"] button')].find((button) => button.textContent?.trim() === m.chat_takeover_confirm()) ?? null);

  /** Opens the composer's permissions menu, as a pointer does, and picks "Ask". */
  async function pickAsk() {
    const settings = [...document.querySelectorAll<HTMLElement>('[data-onboarding="model-picker"] button')].find((button) => button.getAttribute("aria-label")?.startsWith(m.model_picker_permissions()));
    assert.ok(settings);
    for (const type of ["pointerdown", "mousedown", "pointerup", "mouseup", "click"]) {
      const Kind = type.startsWith("pointer") ? PointerEvent : MouseEvent;
      await act(async () => { settings.dispatchEvent(new Kind(type, { bubbles: true, button: 0, pointerType: "mouse" } as PointerEventInit)); });
    }
    await settle();
    await click([...document.querySelectorAll<HTMLElement>('[role="menuitemradio"]')].find((item) => item.textContent?.includes("Ask")) ?? null);
  }

  test("picking another agent's model in a started chat hands the chat over, with every agent's models in their labs", async () => {
    const chat = await renderChat("/projects/p/tasks/s", {
      harnesses: [codex, claude],
      routes: { "PATCH /api/chat/sessions/s": (init) => ({ session: session("s", { harness: "claude-code", model: (JSON.parse(String(init.body)) as Body).agent?.model }) }) },
    });
    await act(async () => { document.querySelector<HTMLElement>('[data-onboarding="model-picker"] button')!.click(); });
    assert.deepEqual([...document.querySelectorAll<HTMLElement>("[data-section]")].map((section) => section.dataset.section), ["claude", "openai"]);

    await click(document.querySelector<HTMLElement>(`button[aria-label="${m.model_picker_model_on({ model: "Opus 5.5", agent: "Claude Code" })}"]`));
    assert.equal(location.pathname, "/projects/p/tasks/s");
    assert.deepEqual(agentSwitches(chat), [handoff]);
    assert.match(pickerLabel(), /Opus 5\.5/);
  });

  test("picking a model on another account of the chat's agent hands the chat to that account", async () => {
    const work: Harness = { ...codex, profile: { id: "codex-0123456789", name: "Work" } };
    const chat = await renderChat("/projects/p/tasks/s", {
      harnesses: [codex, work],
      routes: { "PATCH /api/chat/sessions/s": () => ({ session: session("s", { profile: "codex-0123456789" }) }) },
    });
    await composer().pick("GPT-6 Astra", "Work");
    assert.deepEqual(agentSwitches(chat).map(({ harness, profile, model }) => ({ harness, profile, model })), [{ harness: "codex", profile: "codex-0123456789", model: "gpt-6-astra" }]);
  });

  test("a handoff the server refuses says why and keeps the chat on its agent", async () => {
    const error = "Claude Code lists no models yet. Sign in to it, then try again.";
    const chat = await renderChat("/projects/p/tasks/s", {
      harnesses: [codex, claude],
      routes: { "PATCH /api/chat/sessions/s": () => Response.json({ error }, { status: 400 }) },
    });
    await composer().pick("Opus 5.5", "Claude Code");
    assert.equal(agentSwitches(chat).length, 1);
    assert.equal(location.pathname, "/projects/p/tasks/s");
    assert.ok(document.body.textContent?.includes(error));
  });

  test("another agent picked during a turn takes the chat over with the next message", async () => {
    const chat = await renderChat("/projects/p/tasks/s", {
      sessions: [session("s", { busy: true })],
      harnesses: [{ ...codex, supportsSteering: true }, claude],
      routes: { "POST /api/chat/sessions/s/takeover": queuedTakeover },
    });
    await composer().pick("Opus 5.5", "Claude Code");
    assert.equal(location.pathname, "/projects/p/tasks/s");
    assert.deepEqual(agentSwitches(chat), []);
    assert.match(pickerLabel(), /Opus 5\.5/);

    await composer().type("take it from here");
    await composer().send();
    const takeovers = () => bodies(chat, "POST /api/chat/sessions/s/takeover");
    assert.deepEqual(takeovers(), [], "nothing is sent until the user agrees to stop the turn");
    const confirm = document.querySelector('[role="dialog"], [role="alertdialog"]')?.textContent ?? "";
    assert.match(confirm, /Codex/, "the dialog names the agent whose turn stops");
    assert.match(confirm, /Claude Code/, "and the agent that takes over");
    await confirmTakeover();
    const sent = takeovers();
    assert.equal(sent.length, 1);
    assert.equal(sent[0].mode, undefined, "a takeover never steers the running turn");
    assert.deepEqual(sent[0].agent, handoff);
  });

  test("a side composer restores its draft and attachments after unmount", async () => {
    const chat = await renderChat(`/projects/p/tasks/s${sideTab("side")}`, { sessions: withSide() });
    await composer(1).type("unsent");
    await composer(1).attach();
    const draft = composer(1).draft;
    await chat.navigate("/projects");
    await chat.navigate(`/projects/p/tasks/s${sideTab("side")}`);
    assert.equal(composer(1).draft, draft);
    assert.equal(composer(1).attachments, 1);
  });

  test("a new workspace starts with empty composers, and late panel cleanups or send refusals cannot restore old drafts", async () => {
    const reply = deferred<Response>();
    const chat = await renderChat(`/projects/p/tasks/s${sideTab("side")}`, {
      sessions: withSide(),
      remote: true,
      routes: { "POST /api/chat/sessions/side/message": () => reply.promise },
    });
    const drafts = () => [composer(0).draft, composer(1).draft];
    const leaveAndReturn = async () => {
      await chat.navigate("/projects/p/tasks/other");
      await chat.navigate(`/projects/p/tasks/s${sideTab("side")}`);
    };
    await composer(0).type("main");
    await composer(1).type("side");
    await leaveAndReturn();
    assert.deepEqual(drafts(), ["main", "side"]);

    await composer(1).send();
    await chat.reconnect();
    await reply.resolve(refused());
    await chat.navigate(`/projects/p/tasks/s${sideTab("side")}`);
    assert.deepEqual(drafts(), ["", ""]);

    await composer(0).type("main");
    await composer(1).type("side");
    await leaveAndReturn();
    assert.deepEqual(drafts(), ["main", "side"]);
  });

  test("a refused takeover keeps the picked agent for the next try", async () => {
    const error = "This chat already uses another ACP agent. Start a new chat for this agent.";
    await renderChat("/projects/p/tasks/s", {
      sessions: [session("s", { busy: true })],
      harnesses: [codex, claude],
      routes: { "POST /api/chat/sessions/s/takeover": () => Response.json({ error }, { status: 400 }) },
    });
    await composer().pick("Opus 5.5", "Claude Code");
    await composer().type("take it from here");
    await composer().send();
    await confirmTakeover();
    assert.ok(document.body.textContent?.includes(error));
    assert.match(pickerLabel(), /Opus 5\.5/);
  });

  test("permissions picked for the pending agent wait for the takeover", async () => {
    const chat = await renderChat("/projects/p/tasks/s", {
      sessions: [session("s", { busy: true })],
      harnesses: [codex, askingPermissions(claude)],
      routes: { "POST /api/chat/sessions/s/takeover": queuedTakeover },
    });
    await composer().pick("Opus 5.5", "Claude Code");
    await pickAsk();
    assert.deepEqual(chat.requests.filter(({ request }) => request.startsWith("PATCH")), [], "the running Codex turn keeps its own permissions");

    await composer().type("take it from here");
    await composer().send();
    await confirmTakeover();
    assert.equal(bodies(chat, "POST /api/chat/sessions/s/takeover")[0]?.agent?.permissionMode, "ask");
  });

  test("permissions picked after a model on the chat's own agent are saved at once", async () => {
    const chat = await renderChat("/projects/p/tasks/s", {
      harnesses: [askingPermissions(codex)],
      routes: { "PATCH /api/chat/sessions/s": (init) => ({ session: session("s", JSON.parse(String(init.body))) }) },
    });
    await composer().pick("GPT-6 Astra");
    await pickAsk();
    assert.deepEqual(bodies(chat, "PATCH /api/chat/sessions/s").flatMap(({ permissionMode }) => permissionMode ? [permissionMode] : []), ["ask"]);
  });

  test("a remote too old to take over says to stop the turn instead", async () => {
    const chat = await renderChat("/projects/p/tasks/s", { sessions: [session("s", { busy: true })], harnesses: [codex, claude], remote: true });
    await composer().pick("Opus 5.5", "Claude Code");
    assert.ok(document.body.textContent?.includes(m.chat_takeover_needs_update()));
    assert.match(pickerLabel(), /GPT/);
    assert.deepEqual(chat.requests.filter(({ request }) => request.startsWith("PATCH") || request.endsWith("/takeover")), []);
  });

  test("another agent picked in a busy side chat stays in the side chat", async () => {
    const chat = await renderChat(`/projects/p/tasks/s${sideTab("side")}`, {
      sessions: [session("s"), session("side", { sideParentSessionId: "s", busy: true })],
      harnesses: [codex, claude],
      routes: { "POST /api/chat/sessions/side/takeover": queuedTakeover },
    });
    await composer(1).pick("Opus 5.5", "Claude Code");
    assert.equal(location.pathname, "/projects/p/tasks/s");
    assert.deepEqual(chat.requests.filter(({ request }) => request.startsWith("PATCH")), []);

    await composer(1).type("side takeover");
    await composer(1).send();
    await confirmTakeover();
    assert.equal(bodies(chat, "POST /api/chat/sessions/side/takeover")[0]?.agent?.harness, "claude-code");
    assert.equal(location.pathname, "/projects/p/tasks/s");
  });
});
