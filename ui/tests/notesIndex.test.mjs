import assert from "node:assert/strict";
import { test } from "node:test";
import { buildKnowledgeGraph, buildNotesIndex, resolveNoteLink } from "../src/notes/notesIndex.ts";

/** @param {unknown} v */
const unk = (v) => v;

/**
 * @param {string} id
 * @param {unknown} content
 */
const paragraph = (id, content) => ({ id, type: "paragraph", content });

/**
 * @param {string} id
 * @param {string} title
 * @param {string | null} folderId
 * @param {Array<Record<string, unknown>>} [blocks]
 */
const note = (id, title, folderId, blocks = []) => ({ id, title, folderId, blocks, updatedAt: 1 });

void test("graph keeps raw link precedence and updates other notes' refs after edits", () => {
  const source = note("source", "Source", "one", [
    paragraph("links", "See [[ SHARED ]] and [[Partial]] and [[Unknown]] and [[id-target]]"),
    paragraph("renamed", [
      { type: "noteLink", props: { noteId: "a-local", raw: "Shared" } },
      { type: "text", text: " and " },
      { type: "noteLink", props: { noteId: "missing-id", raw: " id-target ", display: "custom" } },
    ]),
  ]);
  let notes = [
    source,
    note("z-local", " shared ", "one"),
    note("a-local", "Shared", "one"),
    note("0-other", "SHARED", "two"),
    note("id-target", "Target Title", "two"),
    note("title-target", "id-target", "one"),
    note("partial-local", "Partial intro", "one"),
    note("partial-other", "More Partial", "two"),
  ];
  /** @param {ReturnType<typeof buildNotesIndex>} index */
  const targetIds = (index) => index.outgoing.source.map((ref) => ref.targetNoteId);
  let index = buildNotesIndex(notes);
  assert.deepEqual(unk(targetIds(index)), ["a-local", "partial-local", null, "id-target", "a-local", "id-target"]);
  assert.equal(resolveNoteLink(" SHARED ", notes, "one")?.id, "a-local");
  assert.deepEqual(index.unresolved.source, { Unknown: 1 });

  notes = notes.map((n) => {
    if (n.id === "a-local") return { ...n, title: "New title", updatedAt: 2 };
    if (n.id === "partial-other") return { ...n, folderId: "one", updatedAt: 2 };
    return n;
  });
  const previous = index;
  index = buildNotesIndex(notes, previous);
  assert.equal(unk(index.entries.source), previous.entries.source);
  assert.deepEqual(unk(targetIds(index)), ["z-local", null, null, "id-target", "a-local", "id-target"]);
  assert.equal(index.outgoing.source[4].display, "New title");
  assert.equal(index.outgoing.source[4].context, "New title and custom");
  assert.equal(index.outgoing.source[5].display, "custom");
  assert.equal(index.backlinks["a-local"][0].count, 1);

  notes = notes.map((n) => n.id === "z-local" ? { ...n, deletedAt: 3 } : n);
  index = buildNotesIndex(notes, index);
  assert.equal(index.outgoing.source[0].targetNoteId, "0-other");
  notes = notes.map((n) => n.id === "z-local" ? { ...n, deletedAt: undefined } : n);
  index = buildNotesIndex(notes, index);
  assert.equal(index.outgoing.source[0].targetNoteId, "z-local");

  notes = notes.map((n) => n.id === "source"
    ? { ...n, blocks: [paragraph("edited", "Plain text replacement")], updatedAt: 4 }
    : n);
  index = buildNotesIndex(notes, index);
  assert.deepEqual(index.outgoing.source, []);
  assert.deepEqual(index.backlinks, {});
  assert.equal(index.entries.source.blocks.edited.plainText, "Plain text replacement");
});

void test("multi-block pasted orx-note:// deep links preserve targetNoteId and blockId anchors, and cache invalidates cleanly", () => {
  const pastedBlock = {
    id: "multi_paste",
    type: "paragraph",
    content: [
      {
        type: "link",
        href: "orx-note://target_a#blk_intro",
        content: [{ type: "text", text: "↗ Alpha Note › Intro line", styles: {} }],
      },
      { type: "text", text: "\n", styles: {} },
      {
        type: "link",
        href: "orx-note://target%20b#blk%20math",
        content: "↗ Beta Note › Formula",
      },
    ],
  };
  let notes = [
    note("src", "Source", "f1", [pastedBlock, paragraph("body", "Unrelated body paragraph")]),
    note("target_a", "Alpha Note", "f1", [paragraph("blk_intro", "Intro line")]),
    note("target b", "Beta Note", "f2", [paragraph("blk math", "Formula")]),
  ];

  assert.equal(resolveNoteLink("orx-note://target_a#blk_intro", notes, "f1")?.id, "target_a");
  assert.equal(resolveNoteLink("orx-note://target%20b#blk%20math", notes, "f1")?.id, "target b");

  const idx1 = buildNotesIndex(notes);
  assert.deepEqual(
    idx1.outgoing.src.map((r) => [r.targetNoteId, r.anchor]),
    [
      ["target_a", "blk_intro"],
      ["target b", "blk math"],
    ],
  );
  assert.equal(idx1.unresolved.src, undefined);
  assert.equal(idx1.backlinks.target_a[0].refs[0].anchor, "blk_intro");
  assert.equal(idx1.backlinks["target b"][0].refs[0].anchor, "blk math");

  // Plain body edit without link/title/folder change reuses the resolved backlink graph
  notes = notes.map((n) =>
    n.id === "src"
      ? { ...n, blocks: [pastedBlock, paragraph("body", "Updated plain paragraph")], updatedAt: 2 }
      : n,
  );
  const idx2 = buildNotesIndex(notes, idx1);
  assert.strictEqual(unk(idx2.backlinks), idx1.backlinks);
  assert.strictEqual(unk(idx2.resolved), idx1.resolved);
  assert.equal(idx2.entries.src.blocks.body.plainText, "Updated plain paragraph");

  // Tag edit invalidates NoteIndexEntry even if updatedAt and blocks reference did not change
  notes = notes.map((n) => (n.id === "target_a" ? { ...n, tags: ["fresh-tag"] } : n));
  const idx3 = buildNotesIndex(notes, idx2);
  assert.deepEqual(unk(idx3.entries.target_a.tags), ["fresh-tag"]);
});

void test("case variants of an unresolved title share one weighted graph edge per source", () => {
  const index = buildNotesIndex([note("src", "Source", null, [paragraph("links", "[[Ada]] [[ADA]] [[Ada]]")])]);
  const { nodes, edges } = buildKnowledgeGraph(index);
  assert.deepEqual(unk(edges.map((edge) => [edge.target, edge.weight])), [["unresolved:ada", 3]]);
  assert.deepEqual(unk(nodes.map((node) => [node.label, node.degree])), [["Source", 1], ["Ada", 1]]);
});
