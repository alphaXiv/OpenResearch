import assert from "node:assert/strict";
import test from "node:test";
import { loadPendingNoteEdits, releasePendingNoteEditsForTab, storePendingNoteEdits } from "../src/notes/pendingNoteEdits.ts";

const key = "openresearch-pending-note-edits-v1";

/**
 * @param {unknown} val
 * @returns {Record<string, unknown>}
 */
function asObj(val) {
  assert.ok(val && typeof val === "object" && !Array.isArray(val));
  /** @type {Record<string, unknown>} */
  const out = {};
  for (const [k, v] of Object.entries(val)) out[k] = v;
  return out;
}

/**
 * @returns {Record<string, unknown>[]}
 */
function readStoredRows() {
  const raw = localStorage.getItem(key);
  assert.ok(raw !== null);
  /** @type {unknown} */
  const parsed = JSON.parse(raw);
  assert.ok(Array.isArray(parsed));
  return parsed.map((row) => asObj(row));
}

/** @param {string} title */
const draft = (title) => new Map([["shared", {
  baseline: null,
  draft: { id: "shared", title, blocks: [], folderId: null, updatedAt: 123 },
}]]);

void test("repeated saves of the same note keep both tabs' crash-recovery copies", () => {
  storePendingNoteEdits(draft("First tab"), 1000);
  sessionStorage.clear();
  assert.equal(loadPendingNoteEdits(1100).size, 0);
  storePendingNoteEdits(draft("Second tab"), 1200);
  storePendingNoteEdits(draft("Second tab, edited"), 1300);
  assert.deepEqual(readStoredRows().map((row) => asObj(row.draft).title), ["First tab", "Second tab, edited"]);
  storePendingNoteEdits(new Map(), 1400);
  assert.deepEqual(readStoredRows().map((row) => asObj(row.draft).title), ["First tab"]);
});

void test("a journal flush keeps a peer draft released since this tab last loaded", () => {
  localStorage.clear();
  sessionStorage.clear();
  loadPendingNoteEdits(1000);
  const myTab = sessionStorage.getItem("openresearch-pending-tab-id-v1");
  sessionStorage.clear();
  storePendingNoteEdits(draft("Closed tab"), 1100);
  releasePendingNoteEditsForTab();
  sessionStorage.clear();
  sessionStorage.setItem("openresearch-pending-tab-id-v1", myTab);
  storePendingNoteEdits(new Map(), 1200);
  assert.equal(loadPendingNoteEdits(1300).get("shared")?.draft.title, "Closed tab");
  storePendingNoteEdits(new Map(), 1400);
  assert.equal(localStorage.getItem(key), null);
});

void test("a pagehide flush after the journal listener leaves the latest draft immediately recoverable", () => {
  storePendingNoteEdits(draft("Before pagehide"), 1000);
  window.addEventListener("pagehide", () => storePendingNoteEdits(draft("Final keystroke"), 1100), { once: true });
  window.dispatchEvent(new Event("pagehide"));
  window.dispatchEvent(new Event("pageshow"));
  sessionStorage.clear();
  assert.equal(loadPendingNoteEdits(1200).get("shared")?.draft.title, "Final keystroke");
  assert.equal(readStoredRows().length, 1);
  storePendingNoteEdits(new Map(), 1300);
});

void test("a memory-only draft takes precedence over an older persistent copy", (t) => {
  storePendingNoteEdits(draft("Earlier"), 1000);
  const denied = t.mock.method(Storage.prototype, "setItem", () => { throw new DOMException("Full", "QuotaExceededError"); });
  storePendingNoteEdits(draft("Latest"), 1100);
  assert.equal(loadPendingNoteEdits(1200).get("shared")?.draft.title, "Latest");
  denied.mock.restore();
  storePendingNoteEdits(new Map(), 1300);
});

void test("an unreadable shared journal survives a later save to the session mirror", () => {
  localStorage.setItem(key, "{incomplete journal");
  storePendingNoteEdits(draft("Session copy"), 1000);
  assert.equal(localStorage.getItem(key), "{incomplete journal");
  assert.equal(loadPendingNoteEdits(1100).get("shared")?.draft.title, "Session copy");
});
