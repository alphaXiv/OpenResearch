import { EditorView } from "@codemirror/view";
import assert from "node:assert/strict";
import { afterEach, beforeEach, describe, test } from "node:test";
import { act, useRef } from "react";
import { Message } from "../src/components/chat/Message.tsx";
import { ComposerEditor, type ChipSource, type ComposerEditorHandle } from "../src/components/ComposerEditor.tsx";
import { PlanStrip } from "../src/components/PlanStrip.tsx";
import { useComposerFocus } from "../src/components/useComposerFocus.ts";
import { EMPTY_COMPOSER_STASH, mergeFailedComposer, type ComposerAttachment } from "../src/composerStash.ts";
import { ltr } from "../src/i18n.ts";
import { m } from "../src/paraglide/messages.js";
import { annotate, assistantMessage, codex, composer, deferred, emit, refused, renderChat, session, userMessage } from "./chat.ts";
import { find, press, render, settle, type as typeInto, type RouteHandler } from "./render.ts";

const ignore = () => {};
const chipSource = (attachments = new Map<number, ComposerAttachment>()): ChipSource => ({
  isCommand: () => false,
  skill: () => undefined,
  message: () => undefined,
  chat: () => undefined,
  isPath: () => false,
  attachment: (id) => attachments.get(id),
});
/** The editor's props a test doesn't watch. */
const quiet = {
  onChange: ignore, onKeyDown: ignore, onSubmit: ignore, onFiles: ignore, onPaste: ignore,
  placeholder: "Message", plain: false, readOnly: false, projectId: "p", draftKey: "draft", resizeKey: "composer-height",
};
const sideTab = (sessionId: string) => `?pane=${encodeURIComponent(JSON.stringify({ kind: "side", sessionId }))}`;
const editorOf = (field: HTMLElement) => EditorView.findFromDOM(field)!;

describe("composer focus", () => {
  let frames: (FrameRequestCallback | null)[] = [];
  const { requestAnimationFrame, cancelAnimationFrame } = window;
  beforeEach(() => {
    frames = [];
    window.requestAnimationFrame = (callback) => frames.push(callback);
    window.cancelAnimationFrame = (id) => { frames[id - 1] = null; };
  });
  afterEach(() => { Object.assign(window, { requestAnimationFrame, cancelAnimationFrame }); });
  const flush = () => act(async () => { for (const frame of frames.splice(0)) frame?.(0); });

  interface FocusProps { nonce?: number; ready?: boolean; projectId?: string; activeId?: string | null; inert?: boolean }
  let requestNewChat: (projectId: string) => void = ignore;
  function FocusedComposer({ nonce = 0, ready = true, projectId = "p", activeId = null, inert = false }: FocusProps) {
    const ref = useRef<ComposerEditorHandle>(null);
    requestNewChat = useComposerFocus(ref, nonce, ready, projectId, activeId);
    return (
      <>
        <div inert={inert}>
          <ComposerEditor {...quiet} ref={ref} value="side question" chipSource={chipSource()} projectId={projectId} />
        </div>
        <button>elsewhere</button>
        <div role="search"><input aria-label="Find" /></div>
      </>
    );
  }

  /** A composer whose props follow each `update`. */
  async function focusable(initial: FocusProps = {}) {
    let props = initial;
    const view = await render(<FocusedComposer {...props} />);
    const field = view.container.querySelector<HTMLElement>(".cm-content")!;
    return {
      focused: () => document.activeElement === field,
      caret: () => editorOf(field).state.selection.main.head,
      update: (next: FocusProps) => view.rerender(<FocusedComposer {...(props = { ...props, ...next })} />),
      elsewhere: () => act(async () => { view.container.querySelector("button")!.focus(); }),
      search: () => act(async () => { view.container.querySelector<HTMLElement>("[role=search] input")!.focus(); }),
    };
  }

  test("composer focus waits until the chat is ready and does not steal focus afterward", async () => {
    const chat = await focusable({ nonce: 1, ready: false });
    await flush();
    assert.equal(chat.focused(), false);
    await chat.update({ ready: true });
    await flush();
    assert.equal(chat.focused(), true);
    assert.equal(chat.caret(), "side question".length);
    await chat.elsewhere();
    await chat.update({ ready: false });
    await chat.update({ ready: true });
    await flush();
    assert.equal(chat.focused(), false);
  });

  test("a new nonce requests focus, but the default and unchanged nonce do not", async () => {
    const chat = await focusable();
    await flush();
    assert.equal(chat.focused(), false);
    for (const nonce of [1, 2]) {
      await chat.update({ nonce });
      await flush();
      assert.equal(chat.focused(), true);
      await chat.elsewhere();
      await chat.update({ activeId: `rerender-${nonce}` });
      await flush();
      assert.equal(chat.focused(), false);
    }
  });

  test("search navigation consumes composer focus without leaving the search field", async () => {
    const chat = await focusable();
    await chat.search();
    const field = document.activeElement;
    await chat.update({ nonce: 1 });
    await flush();
    assert.equal(document.activeElement, field, "focus stays in the search field");

    await chat.elsewhere();
    await chat.update({ ready: false });
    await chat.update({ ready: true });
    await flush();
    assert.equal(chat.focused(), false, "a request search consumed stays consumed");
  });

  test("loading cancels scheduled focus without consuming its request", async () => {
    const chat = await focusable({ nonce: 1 });
    await chat.update({ ready: false });
    await flush();
    assert.equal(chat.focused(), false);
    await chat.update({ ready: true });
    await flush();
    assert.equal(chat.focused(), true);
  });

  test("unsuccessful focus leaves the request pending", async () => {
    const chat = await focusable({ nonce: 1, inert: true });
    await flush();
    assert.equal(chat.focused(), false);
    await chat.update({ inert: false, ready: false });
    await chat.update({ ready: true });
    await flush();
    assert.equal(chat.focused(), true);
  });

  test("new-chat focus waits for the requested project and new-chat route", async () => {
    const chat = await focusable({ activeId: "existing" });
    await act(async () => { requestNewChat("other"); });
    await flush();
    assert.equal(chat.focused(), false);
    await chat.update({ projectId: "other", activeId: null, ready: false });
    await flush();
    assert.equal(chat.focused(), false);
    await chat.update({ ready: true });
    await flush();
    assert.equal(chat.focused(), true);
  });

  test("opening a side chat focuses its composer each time, and navigating to one does not", async () => {
    const chat = await renderChat("/projects/p/tasks/s", { sessions: [session("s"), session("side", { sideParentSessionId: "s" })] });
    const focused = () => document.activeElement === composer(1).field();
    const blur = () => act(async () => { (document.activeElement as HTMLElement | null)?.blur(); });
    const open = async () => {
      await act(async () => { find(`button[aria-label="${m.side_chat_open()}"]`)!.click(); });
      await settle();
      await flush();
    };

    await open();
    assert.equal(focused(), true);
    await blur();
    await open();
    assert.equal(focused(), true);

    await blur();
    await chat.navigate(`/projects/p/tasks/s${sideTab("side")}`);
    await flush();
    assert.equal(focused(), false);
  });
});

describe("composer attachment chips", () => {
  const PNG = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
  const attachments = new Map<number, ComposerAttachment>([
    [1, { id: 1, dataUrl: PNG, mediaType: "image/png", name: "chart.png", size: 70 }],
    [2, { id: 2, dataUrl: `data:text/markdown;base64,${btoa("# Notes\nsecond line")}`, mediaType: "text/markdown", name: "notes.md", size: 19 }],
    [3, { id: 3, dataUrl: `data:application/zip;base64,${btoa("PK\u0000\u0000")}`, mediaType: "application/zip", name: "data.zip", size: 4 }],
  ]);

  async function draft(value: string) {
    const changes: string[] = [];
    const view = await render(<ComposerEditor {...quiet} ref={null} value={value} onChange={(next) => { changes.push(next); }} chipSource={chipSource(attachments)} />);
    const field = view.container.querySelector<HTMLElement>(".cm-content")!;
    return {
      editor: editorOf(field),
      chips: () => [...field.querySelectorAll<HTMLElement>("[data-chip]")].map((chip) => chip.title),
      chip: (name: string) => field.querySelector<HTMLElement>(`[data-chip][title="${name}"]`)!,
      remove: (name: string) => act(async () => { field.querySelector<HTMLElement>(`[data-chip-remove][aria-label*="${name}"]`)!.click(); }),
      changes,
    };
  }
  const hover = (element: HTMLElement) => act(async () => { element.dispatchEvent(new MouseEvent("mouseover", { bubbles: true })); });
  const dialog = () => find('[role="dialog"]');

  test("adjacent attachment tokens aren't hidden as a reference link when the caret leaves", async () => {
    const chat = await draft("[Image #1][File #2]\nsecond line");
    await act(async () => { chat.editor.dispatch({ selection: { anchor: chat.editor.state.doc.length } }); });
    assert.deepEqual(chat.chips(), ["chart.png", "notes.md"]);
    await act(async () => { chat.editor.dispatch({ selection: { anchor: 0 } }); });
    assert.deepEqual(chat.chips(), ["chart.png", "notes.md"]);
  });

  test("an attachment's remove button takes only its own token out of the draft", async () => {
    const chat = await draft("look [Image #1] and [File #2] here");
    await chat.remove("chart.png");
    assert.equal(chat.editor.state.doc.toString(), "look and [File #2] here");
    assert.deepEqual(chat.chips(), ["notes.md"]);
  });

  test("a picture chip names the file and its size, and hovering it shows the picture", async () => {
    const chip = (await draft("look [Image #1]")).chip("chart.png");
    assert.match(chip.textContent ?? "", /^chart\.png\s*70 B/);
    assert.equal(chip.querySelector("img")?.src, PNG);
    assert.equal(document.querySelector('img[alt="chart.png"]'), null);

    await hover(chip);
    assert.equal(document.querySelector<HTMLImageElement>('img[alt="chart.png"]')?.src, PNG);
  });

  test("a file chip is one line like a picture's: its icon, name and size", async () => {
    const chip = (await draft("see [File #2]")).chip("notes.md");
    assert.match(chip.textContent ?? "", /^notes\.md\s*19 B/);
    assert.ok(chip.querySelector("svg"));
  });

  test("hovering a text file shows its first lines, and a file with nothing to show shows nothing", async () => {
    const chat = await draft("[File #2] [File #3]");
    await hover(chat.chip("notes.md"));
    assert.match(document.querySelector("pre")?.textContent ?? "", /^# Notes\nsecond line$/);

    await hover(chat.chip("data.zip"));
    assert.equal(document.querySelector("pre"), null);
  });

  test("clicking a file chip opens the file, and Escape closes it", async () => {
    const chat = await draft("[File #2]");
    await act(async () => { chat.chip("notes.md").click(); });
    assert.match(dialog()?.textContent ?? "", /notes\.md/);
    assert.match(dialog()?.querySelector("pre")?.textContent ?? "", /second line/);
    assert.equal(chat.changes.length, 0);

    await press("Escape");
    await settle();
    assert.equal(dialog(), null);
  });

  test("a file that isn't text opens with a note instead of its bytes", async () => {
    const chat = await draft("[File #3]");
    await act(async () => { chat.chip("data.zip").click(); });
    assert.equal(dialog()?.querySelector("pre"), null);
    assert.ok(dialog()?.textContent?.includes(m.file_viewer_binary_file_no_inline_preview()));
  });

  test("clicking a picture chip opens the image viewer", async () => {
    const chat = await draft("[Image #1]");
    await act(async () => { chat.chip("chart.png").click(); });
    assert.equal(find<HTMLImageElement>('[role="dialog"] img')?.src, PNG);
  });

  test("a chip's remove button doesn't open it", async () => {
    const chat = await draft("[File #2] after");
    await chat.remove("notes.md");
    assert.equal(dialog(), null);
    assert.equal(chat.editor.state.doc.toString(), "after");
  });

  test("a focused attachment chip opens on Enter and is removed by Delete", async () => {
    const chat = await draft("a [File #2] b");
    const chip = chat.chip("notes.md");
    assert.equal(chip.getAttribute("role"), "button");
    assert.equal(chip.tabIndex, 0);

    await act(async () => { chip.focus(); });
    await press("Enter", chip);
    assert.ok(dialog());
    await press("Escape");
    await settle();

    await press("Delete", chip);
    assert.equal(chat.editor.state.doc.toString(), "a b");
  });
});

describe("IME input in editors that submit on Enter", () => {
  /** Either signal a browser gives for a keydown an input method owns; WebKit sends only the 229 keyCode once composition has ended. */
  const composing: KeyboardEventInit[] = [{ isComposing: true }, { keyCode: 229 }];

  /** Dispatches a keydown on `target`; reports whether it was handled and whether it reached the window. */
  async function key(target: HTMLElement, name: string, init: KeyboardEventInit = {}) {
    let bubbled = false;
    const listen = () => { bubbled = true; };
    window.addEventListener("keydown", listen);
    const event = new KeyboardEvent("keydown", { key: name, bubbles: true, cancelable: true, ...init });
    await act(async () => {
      target.focus();
      target.dispatchEvent(event);
    });
    window.removeEventListener("keydown", listen);
    await settle();
    return { prevented: event.defaultPrevented, bubbled };
  }

  /** Each editor holding "draft", with what it has submitted. */
  const editors: Record<string, () => Promise<{ field: () => HTMLElement; submitted: string[] }>> = {
    async composer() {
      const submitted: string[] = [];
      const { container } = await render(
        <ComposerEditor {...quiet} ref={null} value="draft" chipSource={chipSource()} onSubmit={() => { submitted.push(editorOf(field()).state.doc.toString()); }} />,
      );
      const field = () => container.querySelector<HTMLElement>(".cm-content")!;
      return { field, submitted };
    },
    async "edit/resend"() {
      const submitted: string[] = [];
      await render(
        <Message
          message={userMessage("u1", "draft")}
          activePermissionId={null}
          forkCount={1}
          forkIndex={0}
          forkDisabled={false}
          branchDisabled={false}
          onFork={(_, text) => { submitted.push(text); }}
          onSelectFork={ignore}
          onRecover={ignore}
        />,
      );
      await act(async () => { find(`button[aria-label="${m.chat_panel_edit_and_re_send()}"]`)!.click(); });
      return { field: () => find(`textarea[aria-label="${m.chat_panel_edit_message()}"]`)!, submitted };
    },
    async "plan revision"() {
      const submitted: string[] = [];
      await render(
        <PlanStrip synthesized={false} agentLabel="Codex" showResumeModes={false} onView={ignore} onApprove={ignore} onReject={ignore} onRevise={(note) => { submitted.push(note); }} />,
      );
      await act(async () => { find("button", m.plan_strip_revise_05bacc9())!.click(); });
      const field = () => find<HTMLTextAreaElement>(`textarea[placeholder="${m.plan_strip_what_should_change_optional()}"]`)!;
      await typeInto(field(), "draft");
      return { field, submitted };
    },
  };

  for (const [name, open] of Object.entries(editors)) {
    test(`${name} leaves IME Enter to the input method`, async () => {
      const editor = await open();
      for (const init of composing) {
        assert.deepEqual(await key(editor.field(), "Enter", init), { prevented: false, bubbled: false }, JSON.stringify(init));
      }
      assert.deepEqual(editor.submitted, []);
      assert.equal((await key(editor.field(), "Enter")).prevented, true);
      assert.deepEqual(editor.submitted, ["draft"]);
    });

    test(`IME Escape in ${name} cannot bubble to the stop-turn shortcut`, async () => {
      const editor = await open();
      for (const init of composing) {
        assert.deepEqual(await key(editor.field(), "Escape", init), { prevented: false, bubbled: false }, JSON.stringify(init));
      }
      assert.ok(editor.field());
    });
  }

  test("composition ending before WebKit's confirming keydown does not submit", async () => {
    const editor = await editors.composer();
    await act(async () => { editor.field().dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true })); });
    await key(editor.field(), "Enter", { isComposing: true });
    assert.deepEqual(editor.submitted, []);
    await act(async () => { editor.field().dispatchEvent(new CompositionEvent("compositionend", { bubbles: true })); });
    await key(editor.field(), "Enter", { keyCode: 229 });
    assert.deepEqual(editor.submitted, []);
    await key(editor.field(), "Enter");
    assert.deepEqual(editor.submitted, ["draft"]);
  });
});

describe("recovering a failed send", () => {
  const transcripts = { s: [userMessage("u1", "hello"), assistantMessage("a1", "Keep the old selection in mind.", "u1"), userMessage("u2", "and next?", "a1")] };
  const lost = () => new TypeError("Failed to fetch");
  /** Whether the transcript reports that a message was not sent. */
  const reported = (error = "refused") => document.body.textContent?.includes(m.chat_message_not_sent({ error: ltr(error) })) ?? false;
  const warnsLost = (warning: string | null) => assert.ok(warning?.includes(m.request_connection_lost()), warning ?? "no warning");

  /**
   * Chat `s` with "original" in its composer, citing an image and a selected passage unless `steering`; its first send waits on `reply`.
   * `submission` answers whether a send whose reply was lost arrived.
   */
  async function compose({ busy = false, steering = false, submission = (() => ({ accepted: false })) as RouteHandler } = {}) {
    const reply = deferred();
    let sends = 0;
    const sessions = [session("s", { busy })];
    const chat = await renderChat("/projects/p/tasks/s", {
      sessions,
      transcripts,
      harnesses: [{ ...codex, supportsSteering: steering }],
      routes: {
        "POST /api/chat/sessions/s/message": () => sends++ ? { ok: true } : reply.promise,
        "GET /api/chat/sessions/s/submissions/*": submission,
      },
    });
    const input = composer();
    await input.type("original");
    if (!steering) {
      await input.attach();
      await annotate("old selection");
    }
    const reopen = async () => {
      await chat.navigate("/projects/p/tasks/s");
      return composer();
    };
    return {
      chat,
      input,
      original: input.draft,
      reply,
      sessions,
      unmount: () => chat.navigate("/projects"),
      reopen,
    };
  }

  test("recovery keeps annotations whose IDs collide but whose text differs", () => {
    const failed = { ...EMPTY_COMPOSER_STASH, draft: "original", annotations: [{ id: "a", text: "old selection" }] };
    const current = { ...EMPTY_COMPOSER_STASH, draft: "newer", annotations: [{ id: "a", text: "new selection" }] };
    const restored = mergeFailedComposer(current, failed);
    assert.equal(restored.draft, "original\n\nnewer");
    assert.deepEqual(restored.annotations.map((item) => item.text), ["old selection", "new selection"]);
    assert.notEqual(restored.annotations[0].id, restored.annotations[1].id);
    assert.deepEqual(mergeFailedComposer(failed, failed).annotations, failed.annotations);
  });

  test("a refused send after unmount restores its content, reports the refusal, and never asks whether it arrived", async () => {
    const lookups: string[] = [];
    const chat = await compose({ submission: (_init, path) => { lookups.push(path); return { accepted: true }; } });
    await chat.input.send();
    await chat.unmount();
    await chat.reply.resolve(refused());
    const input = await chat.reopen();
    assert.equal(input.draft, chat.original);
    assert.equal(input.attachments, 1);
    assert.equal(input.annotations, 1);
    assert.equal(input.warning, null);
    assert.ok(reported());
    assert.deepEqual(lookups, []);
  });

  test("an unconfirmed send after unmount keeps its content and warns in the composer", async () => {
    const chat = await compose();
    await chat.input.send();
    await chat.unmount();
    await chat.reply.reject(lost());
    const input = await chat.reopen();
    assert.equal(input.draft, chat.original);
    warnsLost(input.warning);
    assert.equal(reported(m.request_connection_lost()), false);
  });

  test("an accepted send whose response was lost is looked up by its client ID and stays cleared", async () => {
    const lookups: string[] = [];
    const chat = await compose({ submission: (_init, path) => { lookups.push(path); return { accepted: true }; } });
    await chat.input.send();
    await chat.reply.reject(lost());
    const clientTurnId = String(chat.chat.sent()[0].clientTurnId);
    assert.match(clientTurnId, /^ct_/);
    assert.deepEqual(lookups, [`/api/chat/sessions/s/submissions/${clientTurnId}`]);
    assert.equal(chat.input.draft, "");
    assert.equal(chat.input.warning, null);
  });

  test("an unchanged retry in the same composer keeps its client ID and clears the warning", async () => {
    const chat = await compose();
    await chat.input.send();
    await chat.reply.reject(lost());
    warnsLost(chat.input.warning);
    await chat.input.send();
    const [first, retry] = chat.chat.sent();
    assert.equal(retry.clientTurnId, first.clientTurnId);
    assert.equal(chat.input.warning, null);
  });

  test("editing a recovered draft sends it as a new message and keeps the warning", async () => {
    const chat = await compose();
    await chat.input.send();
    await chat.reply.reject(lost());
    await chat.input.type("changed request");
    await chat.input.send();
    const [first, next] = chat.chat.sent();
    assert.notEqual(next.clientTurnId, first.clientTurnId);
    warnsLost(chat.input.warning);
  });

  test("a lost steered send keeps its ID and delivery mode after a chat switch", async () => {
    const chat = await compose({ busy: true, steering: true });
    await chat.input.send();
    await chat.unmount();
    await chat.reply.reject(lost());
    chat.sessions[0].busy = false;
    await emit("chat.busy", { sessionId: "s", busy: false });
    const input = await chat.reopen();
    await input.send();
    const [first, retry] = chat.chat.sent();
    assert.equal(first.mode, "steer");
    assert.equal(retry.clientTurnId, first.clientTurnId);
    assert.equal(retry.mode, first.mode);
    assert.equal(retry.planMode, first.planMode);
    assert.equal(retry.model, first.model);
    assert.equal(document.querySelectorAll('[data-message-id^="local-"]').length, 0);
  });
});
