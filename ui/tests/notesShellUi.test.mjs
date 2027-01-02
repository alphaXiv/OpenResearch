import assert from "node:assert/strict";
import { test } from "node:test";
import React, { act, useState } from "react";
import { WorkspaceDomContext } from "../src/components/ui/WorkspaceDom.ts";
import { formatShortcut } from "../src/notes/labels.ts";
import { NotesCommandPalette } from "../src/notes/NotesCommandPalette.tsx";
import { NotesSidebar } from "../src/notes/NotesSidebar.tsx";
import {
  filterNotesByTagPrefix,
  noteLocationPath,
  NotesModal,
  NotesSegmentedTabs,
  parsePaletteQuery,
  placePopup,
  pushNoteNavHistory,
  stepNoteNavHistory,
} from "../src/notes/NotesUiPrimitives.tsx";
import { find, press, render, settle, type } from "./render.mjs";

/** @param {unknown} v */
const unk = (v) => v;

/**
 * @param {Element | null | undefined} el
 * @returns {HTMLElement}
 */
function asHtmlEl(el) {
  assert.ok(el instanceof HTMLElement);
  return el;
}

/** @param {Element | null | undefined} el */
async function clickEl(el) {
  const htmlEl = asHtmlEl(el);
  await act(async () => {
    htmlEl.click();
    await Promise.resolve();
  });
}

/**
 * @param {string} id
 * @param {string} title
 * @param {Record<string, unknown>} [extra]
 */
const makeNote = (id, title, extra = {}) => ({
  id,
  title,
  folderId: null,
  parentId: null,
  pinned: false,
  tags: [],
  blocks: [{ id: `${id}-b1`, type: "paragraph", content: [{ type: "text", text: "body" }] }],
  createdAt: 1000,
  updatedAt: 2000,
  ...extra,
});

/**
 * @param {number} count
 * @param {{ center?: boolean }} [opts]
 */
void test("shell navigation history, popup placement, shortcut formatting, and palette query helpers", () => {
  let hist = { stack: [], index: -1 };
  hist = pushNoteNavHistory(hist, "n1");
  hist = pushNoteNavHistory(hist, "n2");
  hist = pushNoteNavHistory(hist, "n3");
  // Stepping back when n2 was deleted skips straight to n1
  const back = stepNoteNavHistory(hist, -1, (id) => id !== "n2");
  assert.equal(back?.noteId, "n1");
  const fwd = stepNoteNavHistory(back.history, 1, (id) => id !== "n2");
  assert.equal(fwd?.noteId, "n3");

  // Popup flips when near right/bottom viewport edge
  const flipped = placePopup({ x: 960, y: 740 }, { width: 180, height: 200 }, { width: 1024, height: 768 });
  assert.equal(flipped.left, 780);
  assert.equal(flipped.top, 540);

  assert.equal(formatShortcut("K", "MacIntel"), "⌘K");
  assert.equal(formatShortcut("K", "Linux x86_64"), "Ctrl K");
  assert.deepEqual(parsePaletteQuery("#rl"), { mode: "tag", text: "rl" });
  assert.deepEqual(parsePaletteQuery("ablation"), { mode: "all", text: "ablation" });

  const tagged = filterNotesByTagPrefix(
    [{ id: "1", tags: ["RL", "PPO"] }, { id: "2", tags: ["CV"] }],
    "rl",
  );
  assert.equal(tagged.length, 1);
  assert.equal(tagged[0].id, "1");

  // Location path handles nested parents, folder prefix, and cyclic parentId safely
  const notesById = new Map([
    ["root", { id: "root", title: "Root", parentId: "leaf", folderId: "f1" }],
    ["leaf", { id: "leaf", title: "Leaf", parentId: "root", folderId: "f1" }],
  ]);
  const foldersById = new Map([["f1", "Experiments"]]);
  assert.equal(
    noteLocationPath(notesById.get("leaf"), notesById, foldersById, "Untitled"),
    "Experiments › Root",
  );
});

void test("NotesModal portals into WorkspaceDomContext.portalContainer, navigates tabs by keyboard, and closes on Escape", async () => {
  const portalHost = document.body.appendChild(document.createElement("div"));
  portalHost.dataset.testPortal = "machine-1";

  function Harness() {
    const [open, setOpen] = useState(false);
    const [tab, setTab] = useState("preview");
    return React.createElement(
      WorkspaceDomContext.Provider,
      { value: { portalContainer: portalHost, id: (n) => `m1-${n}` } },
      React.createElement(
        "button",
        { type: "button", onClick: () => setOpen(true) },
        "Open Modal",
      ),
      open &&
        React.createElement(
          NotesModal,
          {
            ariaLabel: "测试弹窗",
            title: "测试标题",
            onClose: () => setOpen(false),
            headerCenter: React.createElement(NotesSegmentedTabs, {
              ariaLabel: "模式切换",
              value: tab,
              onChange: setTab,
              items: [
                { id: "preview", label: "预览" },
                { id: "diff", label: "对比" },
              ],
            }),
          },
          React.createElement("div", null, `active:${tab}`),
        ),
    );
  }

  try {
    await render(React.createElement(Harness));
    const trigger = asHtmlEl(find("button", "Open Modal"));
    trigger.focus();
    await clickEl(trigger);
    await settle();

    const dialog = portalHost.querySelector('[role="dialog"][aria-label="测试弹窗"]');
    assert.ok(dialog, "dialog must portal into WorkspaceDomContext.portalContainer");

    const previewTab = portalHost.querySelector('[role="tab"][aria-selected="true"]');
    assert.equal(previewTab?.textContent, "预览");
    await press("ArrowRight", previewTab);
    assert.ok(portalHost.textContent.includes("active:diff"));

    await press("Escape", dialog);
    await settle();
    assert.equal(portalHost.querySelector('[role="dialog"]'), null);
  } finally {
    portalHost.remove();
  }
});

void test("NotesSidebar exposes ARIA treeview, keyboard navigation, portaled context menu, and 2-step trash confirmations", async () => {
  const portalHost = document.body.appendChild(document.createElement("div"));
  const selected = [];
  let emptied = 0;
  const purged = [];

  const notes = [
    makeNote("n1", "Alpha Baseline", { folderId: "f1" }),
    makeNote("n2", "Reward Ablation"),
  ];
  const trashedNotes = [makeNote("t1", "Old Draft")];
  const folders = [{ id: "f1", name: "RL Lab", collapsed: false }];

  try {
    await render(
      React.createElement(
        WorkspaceDomContext.Provider,
        { value: { portalContainer: portalHost, id: (n) => n } },
        React.createElement(NotesSidebar, {
          notes,
          trashedNotes,
          folders,
          activeNoteId: "n1",
          railCollapsed: false,
          trashOpen: true,
          onSetTrashOpen: () => {},
          onSetRailCollapsed: () => {},
          onSelectNote: (id) => selected.push(id),
          onNewNote: () => {},
          onDuplicateNote: () => {},
          onDeleteNote: () => {},
          onRestoreNote: () => {},
          onPurgeNote: (id) => purged.push(id),
          onEmptyTrash: () => {
            emptied += 1;
          },
          onRenameNote: () => {},
          onToggleNotePinned: () => {},
          onMoveNote: () => {},
          onNewFolder: () => "f2",
          onRenameFolder: () => {},
          onToggleFolderCollapsed: () => {},
          onDeleteFolder: () => {},
        }),
      ),
    );

    const splitter = asHtmlEl(document.querySelector('aside [role="separator"]'));
    assert.equal(splitter.tabIndex, 0);
    splitter.focus();
    await press("Home", splitter);
    const minWidth = Number(splitter.getAttribute("aria-valuemin"));
    assert.equal(unk(asHtmlEl(splitter.closest("aside")).style.width), `${minWidth}px`);
    splitter.style.direction = "rtl";
    await press("ArrowLeft", splitter);
    assert.equal(unk(Number(splitter.getAttribute("aria-valuenow"))), minWidth + 16);
    assert.equal(unk(Number(localStorage.getItem("openresearch-notes-sidebar-width"))), minWidth + 16);

    const tree = document.body.querySelector('[role="tree"]');
    assert.ok(tree, "sidebar renders a WAI-ARIA tree");
    const items = [...tree.querySelectorAll('[role="treeitem"]')];
    assert.equal(items.length, 3);
    assert.equal(items[1].getAttribute("aria-selected"), "true");

    // Keyboard ArrowDown moves focus to next treeitem and Enter selects it
    asHtmlEl(items[1]).focus();
    await press("ArrowDown", items[1]);
    assert.equal(document.activeElement, items[2]);
    await press("Enter", items[2]);
    assert.deepEqual(selected, ["n2"]);

    // Right-click opens context menu inside WorkspaceDomContext.portalContainer
    await act(async () => {
      items[1].dispatchEvent(
        new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 40, clientY: 60 }),
      );
      await Promise.resolve();
    });
    await settle();
    const menu = portalHost.querySelector('[role="menu"]');
    assert.ok(menu, "context menu portals into WorkspaceDomContext.portalContainer");
    await press("Escape", menu);
    await settle();
    assert.equal(portalHost.querySelector('[role="menu"]'), null);

    // Trash Empty & Purge require 2-step confirmation (never wipe on first click!)
    const emptyBtn = [...document.body.querySelectorAll("button")].find(
      (b) => b.textContent.trim() === "清空" || b.textContent.trim() === "Empty",
    );
    assert.ok(emptyBtn);
    await clickEl(emptyBtn);
    assert.equal(emptied, 0, "first click on Empty Trash only arms confirmation");
    const confirmEmptyBtn = document.body.querySelector(
      'button[aria-label="确认清空回收站"], button[aria-label="Confirm empty trash"]',
    );
    assert.ok(confirmEmptyBtn);
    await clickEl(confirmEmptyBtn);
    assert.equal(emptied, 1);

    const purgeBtn = document.body.querySelector(
      'button[aria-label="永久删除"], button[aria-label="Delete permanently"]',
    );
    assert.ok(purgeBtn);
    await clickEl(purgeBtn);
    assert.equal(purged.length, 0, "first click on Purge Note only arms confirmation");
    const confirmPurgeBtn = [...document.body.querySelectorAll("button")].find((b) =>
      (b.getAttribute("aria-label") ?? "").includes("Old Draft"),
    );
    assert.ok(confirmPurgeBtn);
    await clickEl(confirmPurgeBtn);
    assert.deepEqual(purged, ["t1"]);
  } finally {
    portalHost.remove();
  }
});

void test("NotesCommandPalette caps empty-query recents, supports >command and #tag modes, and portals cleanly", async () => {
  const portalHost = document.body.appendChild(document.createElement("div"));
  const picked = [];
  let historyOpened = 0;
  const notes = Array.from({ length: 9 }, (_, i) =>
    makeNote(`n${i}`, `Note ${i}`, {
      updatedAt: 1000 + i,
      tags: i === 4 ? ["ablation"] : [],
    }),
  );

  try {
    await render(
      React.createElement(
        WorkspaceDomContext.Provider,
        { value: { portalContainer: portalHost, id: (n) => n } },
        React.createElement(NotesCommandPalette, {
          notes,
          trashedCount: 2,
          onSelectNote: (id) => picked.push(id),
          onNewNote: () => {},
          onToggleBacklinks: () => {},
          onOpenComponents: () => {},
          onOpenHistory: () => { historyOpened += 1; },
          onCycleSurface: () => {},
          onOpenTrash: () => {},
          onClose: () => {},
        }),
      ),
    );
    await settle();

    const combobox = portalHost.querySelector('input[role="combobox"]');
    assert.ok(combobox, "command palette portals into WorkspaceDomContext.portalContainer");
    // Empty query: 5 recent notes + 6 quick actions = 11 options (commands stay above the fold)
    const initialOptions = portalHost.querySelectorAll('[role="option"]');
    assert.equal(initialOptions.length, 11);

    await type(combobox, "#abl");
    const tagOptions = portalHost.querySelectorAll('[role="option"]');
    assert.equal(tagOptions.length, 1);
    assert.ok(tagOptions[0].textContent.includes("Note 4"));

    await type(combobox, ">版本历史");
    const cmdOptions = portalHost.querySelectorAll('[role="option"]');
    assert.equal(cmdOptions.length, 1);
    await press("Enter", combobox);
    assert.equal(historyOpened, 1);
  } finally {
    portalHost.remove();
  }
});

