import { EditorView } from "@codemirror/view";
import assert from "node:assert/strict";
import test from "node:test";
import { act, createElement } from "react";
import { ComposerEditor } from "../src/components/ComposerEditor.tsx";
import { m } from "../src/paraglide/messages.js";
import { find, press, render, settle } from "./render.mjs";

const PNG = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
const attachments = new Map([
  [1, { id: 1, dataUrl: PNG, mediaType: "image/png", name: "chart.png", size: 70 }],
  [2, { id: 2, dataUrl: `data:text/markdown;base64,${btoa("# Notes\nsecond line")}`, mediaType: "text/markdown", name: "notes.md", size: 19 }],
  [3, { id: 3, dataUrl: `data:application/zip;base64,${btoa("PK\u0000\u0000")}`, mediaType: "application/zip", name: "data.zip", size: 4 }],
]);
const chipSource = {
  isCommand: () => false, skill: () => undefined, message: () => undefined, chat: () => undefined, isPath: () => false,
  attachment: (id) => attachments.get(id),
};
const ignore = () => {};

async function composer(value) {
  const changes = [];
  const view = await render(createElement(ComposerEditor, {
    value, onChange: (next) => changes.push(next), onKeyDown: ignore, onSubmit: ignore, onFiles: ignore, onPaste: ignore,
    placeholder: "Message", plain: false, chipSource, projectId: "p", draftKey: "draft", resizeKey: "composer-height",
  }));
  const field = view.container.querySelector(".cm-content");
  return {
    editor: EditorView.findFromDOM(field),
    chips: () => [...field.querySelectorAll("[data-chip]")].map((chip) => chip.title),
    chip: (name) => field.querySelector(`[data-chip][title="${name}"]`),
    remove: (name) => act(async () => field.querySelector(`[data-chip-remove][aria-label*="${name}"]`).click()),
    changes,
  };
}

test("adjacent attachment tokens aren't hidden as a reference link when the caret leaves", async () => {
  const chat = await composer("[Image #1][File #2]\nsecond line");
  await act(async () => chat.editor.dispatch({ selection: { anchor: chat.editor.state.doc.length } }));
  assert.deepEqual(chat.chips(), ["chart.png", "notes.md"]);
  await act(async () => chat.editor.dispatch({ selection: { anchor: 0 } }));
  assert.deepEqual(chat.chips(), ["chart.png", "notes.md"]);
});

test("an attachment's remove button takes only its own token out of the draft", async () => {
  const chat = await composer("look [Image #1] and [File #2] here");
  await chat.remove("chart.png");
  assert.equal(chat.editor.state.doc.toString(), "look and [File #2] here");
  assert.deepEqual(chat.chips(), ["notes.md"]);
});

test("a picture chip names the file and its size, and hovering it shows the picture", async () => {
  const chat = await composer("look [Image #1]");
  const chip = chat.chip("chart.png");
  assert.match(chip.textContent, /^chart\.png\s*70 B/);
  assert.equal(chip.querySelector("img").src, PNG);
  assert.equal(document.querySelector('img[alt="chart.png"]'), null);

  await act(async () => chip.dispatchEvent(new MouseEvent("mouseover", { bubbles: true })));
  assert.equal(document.querySelector('img[alt="chart.png"]').src, PNG);
});

test("a file chip is one line like a picture's: its icon, name and size", async () => {
  const chat = await composer("see [File #2]");
  const chip = chat.chip("notes.md");
  assert.match(chip.textContent, /^notes\.md\s*19 B/);
  assert.ok(chip.querySelector("svg"));
});

test("hovering a text file shows its first lines, and a file with nothing to show shows nothing", async () => {
  const chat = await composer("[File #2] [File #3]");
  await act(async () => chat.chip("notes.md").dispatchEvent(new MouseEvent("mouseover", { bubbles: true })));
  assert.match(document.querySelector("pre").textContent, /^# Notes\nsecond line$/);

  await act(async () => chat.chip("data.zip").dispatchEvent(new MouseEvent("mouseover", { bubbles: true })));
  assert.equal(document.querySelector("pre"), null);
});

test("clicking a file chip opens the file, and Escape closes it", async () => {
  const chat = await composer("[File #2]");
  await act(async () => chat.chip("notes.md").click());
  const dialog = find('[role="dialog"]');
  assert.match(dialog.textContent, /notes\.md/);
  assert.match(dialog.querySelector("pre").textContent, /second line/);
  assert.equal(chat.changes.length, 0);

  await press("Escape");
  await settle();
  assert.equal(find('[role="dialog"]'), null);
});

test("a file that isn't text opens with a note instead of its bytes", async () => {
  const chat = await composer("[File #3]");
  await act(async () => chat.chip("data.zip").click());
  const dialog = find('[role="dialog"]');
  assert.equal(dialog.querySelector("pre"), null);
  assert.match(dialog.textContent, new RegExp(m.file_viewer_binary_file_no_inline_preview()));
});

test("clicking a picture chip opens the image viewer", async () => {
  const chat = await composer("[Image #1]");
  await act(async () => chat.chip("chart.png").click());
  assert.equal(find('[role="dialog"] img').src, PNG);
});

test("a chip's remove button doesn't open it", async () => {
  const chat = await composer("[File #2] after");
  await chat.remove("notes.md");
  assert.equal(find('[role="dialog"]'), null);
  assert.equal(chat.editor.state.doc.toString(), "after");
});

test("a focused attachment chip opens on Enter and is removed by Delete", async () => {
  const chat = await composer("a [File #2] b");
  const chip = chat.chip("notes.md");
  assert.equal(chip.getAttribute("role"), "button");
  assert.equal(chip.tabIndex, 0);

  await act(async () => chip.focus());
  await press("Enter", chip);
  assert.ok(find('[role="dialog"]'));
  await press("Escape");
  await settle();

  await press("Delete", chip);
  assert.equal(chat.editor.state.doc.toString(), "a b");
});
