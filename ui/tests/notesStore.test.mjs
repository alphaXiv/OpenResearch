import assert from "node:assert/strict";
import { BlockNoteEditor } from "@blocknote/core";
import { test } from "node:test";
import {
  buildCompactCopy2AiText,
  DEFAULT_TOPBAR_ACTIONS,
  isCustomTopbarActions,
  removeTopbarAction,
  reorderTopbarActions,
} from "../src/notes/topbarConfig.ts";
import {
  buildKnowledgeGraph,
  buildNotesIndex,
  findUnlinkedMentions,
  parseWikiLinkSpec,
  resolveNoteLink,
} from "../src/notes/notesIndex.ts";
import { searchNotesRanked, tokenizeSearchQuery } from "../src/notes/notesSearch.ts";
import {
  emptyNotesTrash,
  getActiveNotes,
  getTrashedNotes,
  restoreKnowledgeNote,
  serializeCompactNote,
  softDeleteKnowledgeNote,
} from "../src/notes/notesStore.ts";
import {
  computeLineDiff,
  computeNoteContentFingerprint,
  pruneNoteHistoryVersions,
  shouldCaptureAutoSnapshot,
} from "../src/notes/noteHistoryStore.ts";
import {
  buildWidgetSrcDoc,
  getCoreNativeComponents,
  isValidComponentId,
  STARTER_COMPONENTS,
} from "../src/notes/widgetTypes.ts";
import {
  buildBlockCopy2AiText,
  buildBlockDeepLink,
  buildComponentLink,
  cloneBlockForDuplicate,
  countBlockWordsAndChars,
  extractBlockShortPreview,
  findBlockInTree,
  formatBlockSubtreeCompact,
  getBlockTypeLabel,
  parseComponentLink,
  parseInternalNoteLink,
  prepareEditorTables,
  pruneBlockDefaults,
  resolveNoteAssetAbsPath,
} from "../src/notes/blockActionHelpers.ts";
import {
  getBlockHierarchyInfo,
  indentBlockInTree,
  moveBlockInTree,
  outdentBlockInTree,
} from "../src/notes/blockHierarchyHelpers.ts";
import {
  applyLatexCompletion,
  autoCloseMathBrace,
  findLatexCompletions,
} from "../src/notes/latexCompletions.ts";
import {
  alphaXivAbsUrl,
  appendMediaAssetToNotes,
  countNoteStats,
  createKnowledgeNote,
  createNoteFolder,
  deleteKnowledgeNote,
  deleteNoteFolder,
  duplicateKnowledgeNote,
  extractAlphaXivPaperId,
  extractBlocksPlainText,
  extractNoteOutline,
  exportNoteToLatex,
  buildNoteShareBundle,
  normalizeKnowledgeNote,
  rebasePendingNotes,
  parseNoteShareBundle,
  extractPaperAcademicDigest,
  buildSummaryNoteBlocks,
  buildFourElementsNoteBlocks,
  parseSocialShareInput,
  upgradeStandalonePaperParagraphs,
  MEDIA_ASSET_NOTE_ID,
  flushScheduledNotesSave,
  getNoteAncestors,
  loadKnowledgeNotes,
  loadNotesSurfaceTheme,
  NOTES_SYNC_ERROR_EVENT,
  renameNoteFolder,
  sanitizeNoteParentCycles,
  saveKnowledgeNotes,
  scheduleSaveKnowledgeNotes,
  searchKnowledgeNotes,
  syncRemoteKnowledgeNotes,
  toggleNoteFolderCollapsed,
  toggleNotePinned,
  updateKnowledgeNote,
} from "../src/notes/notesStore.ts";
import {
  LIVE_TAB_GRACE_MS,
  loadPendingNoteEdits,
  releasePendingNoteEditsForTab,
  restorePendingNoteEdits,
  storePendingNoteEdits,
} from "../src/notes/pendingNoteEdits.ts";
import { getComponentsSnapshot } from "../src/notes/widgetStore.ts";

/** @param {unknown} v */
const unk = (v) => v;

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
 * @param {unknown} val
 * @returns {unknown[]}
 */
function asArr(val) {
  assert.ok(Array.isArray(val));
  return val;
}

/** @param {unknown} raw */
function parseJsonObj(raw) {
  assert.ok(typeof raw === "string");
  /** @type {unknown} */
  const parsed = JSON.parse(raw);
  return asObj(parsed);
}

/** @param {unknown} block */
function firstInlineObj(block) {
  return asObj(asArr(asObj(block).content)[0]);
}

void test("createKnowledgeNote creates a note with a starter toggle block and updates cleanly", () => {
  const { notes, created } = createKnowledgeNote([], { id: "n1", title: "3DGS Notes", icon: "🧪", tags: ["3dgs"] });
  assert.equal(notes.length, 1);
  assert.equal(created.blocks[0].type, "toggleListItem");
  assert.equal(created.icon, "🧪");

  const updated = updateKnowledgeNote(notes, "n1", { title: "3DGS-MCMC Notes", fullWidth: true, fontStyle: "serif" });
  assert.equal(updated[0].title, "3DGS-MCMC Notes");
  assert.equal(updated[0].fullWidth, true);
  assert.equal(updated[0].fontStyle, "serif");

  const pinned = toggleNotePinned(updated, "n1");
  assert.equal(pinned[0].pinned, true);

  const dup = duplicateKnowledgeNote(pinned, "n1", "n2");
  assert.equal(dup.notes.length, 2);
  assert.equal(dup.created?.title, "3DGS-MCMC Notes（副本）");
  assert.equal(dup.created.pinned, false);

  const afterDelete = deleteKnowledgeNote(dup.notes, "n1");
  assert.equal(afterDelete.length, 1);
});

void test("nested sub-pages keep ancestors and reparent children when parent is deleted", () => {
  let { notes } = createKnowledgeNote([], { id: "root", title: "Root" });
  ({ notes } = createKnowledgeNote(notes, { id: "child", title: "Child", parentId: "root" }));
  ({ notes } = createKnowledgeNote(notes, { id: "grand", title: "Grand", parentId: "child" }));

  const ancestors = getNoteAncestors(notes, "grand");
  assert.deepEqual(unk(ancestors.map((n) => n.id)), ["root", "child"]);

  const afterDeleteChild = deleteKnowledgeNote(notes, "child");
  const grand = afterDeleteChild.find((n) => n.id === "grand");
  assert.equal(grand?.parentId, "root");
});

void test("folder operations keep notes ungrouped when a folder is deleted", () => {
  let { folders, created: f1 } = createNoteFolder([], "Papers", "f1");
  folders = toggleNoteFolderCollapsed(folders, "f1");
  assert.equal(folders[0].collapsed, true);

  folders = renameNoteFolder(folders, "f1", "  CVPR Papers  ");
  assert.equal(folders[0].name, "CVPR Papers");

  const { notes } = createKnowledgeNote([], { id: "n1", title: "Note A", folderId: f1.id });
  const cleaned = deleteNoteFolder(folders, notes, "f1");
  assert.equal(cleaned.folders.length, 0);
  assert.equal(cleaned.notes[0].folderId, null);
});

void test("full-text search, stats, and outline extract headings, callouts, and math blocks", () => {
  const blocks = [
    { id: "b1", type: "heading", props: { level: 1, isToggleable: true }, content: "Loss Design" },
    { id: "b2", type: "callout", props: { tone: "tip", icon: "💡" }, content: "Remember cosine schedule" },
    { id: "b3", type: "math", props: { latex: "\\mathcal{L}_{FM}" } },
    {
      id: "b4",
      type: "toggleListItem",
      content: "Hyperparams",
      children: [
        {
          id: "b5",
          type: "paragraph",
          content: [
            { type: "text", text: "lr=3e-4 with " },
            { type: "inlineMath", props: { latex: "\\alpha_t + \\beta_t" } },
          ],
        },
      ],
    },
  ];
  const text = extractBlocksPlainText(blocks);
  assert.ok(text.includes("cosine schedule"));
  assert.ok(text.includes("\\mathcal{L}_{FM}"));
  assert.ok(text.includes("\\alpha_t + \\beta_t"));
  assert.ok(text.includes("lr=3e-4"));

  const stats = countNoteStats(blocks);
  assert.equal(stats.blocks, 5);
  assert.ok(stats.chars > 20);

  const outline = extractNoteOutline(blocks);
  assert.equal(outline.length, 2);
  assert.equal(outline[0].title, "Loss Design");
  assert.equal(outline[1].title, "Hyperparams");

  const { notes } = createKnowledgeNote([], { id: "n1", title: "Training Log", tags: ["vla"], blocks });
  const hits = searchKnowledgeNotes(notes, "cosine");
  assert.equal(hits.length, 1);
  assert.ok(hits[0].snippet?.includes("cosine"));
  assert.equal(searchKnowledgeNotes(notes, "", "vla").length, 1);
  assert.equal(searchKnowledgeNotes(notes, "", "other").length, 0);
});

void test("extractAlphaXivPaperId parses alphaXiv/arXiv URLs and bare IDs", () => {
  assert.equal(extractAlphaXivPaperId("https://www.alphaxiv.org/abs/2404.09526"), "2404.09526");
  assert.equal(extractAlphaXivPaperId("https://arxiv.org/pdf/2501.12345v2?foo=1"), "2501.12345v2");
  assert.equal(extractAlphaXivPaperId("2404.09526"), "2404.09526");
  assert.equal(extractAlphaXivPaperId("not a paper"), null);
  assert.equal(alphaXivAbsUrl("2501.12345v2"), "https://alphaxiv.org/abs/2501.12345");
});

void test("findLatexCompletions and applyLatexCompletion place cursor inside braces", () => {
  const trigger = findLatexCompletions("x + \\fr", 7);
  assert.ok(trigger);
  assert.equal(trigger.items[0].command, "\\frac");
  const applied = applyLatexCompletion("x + \\fr", trigger, trigger.items[0]);
  assert.equal(applied.text, "x + \\frac{}{}");
  assert.equal(applied.cursor, 10); // right inside first `{}`
  assert.equal(findLatexCompletions("plain text", 10), null);
  assert.equal(findLatexCompletions("\\alpha + \\beta", "\\alpha + \\beta".length), null);

  const closed = autoCloseMathBrace("x_", "x_{", 3);
  assert.deepEqual(closed, { value: "x_{}", caret: 3 });
  assert.equal(autoCloseMathBrace("\\", "\\{", 2), null);
});

void test("appendMediaAssetToNotes creates asset inbox, avoids duplicates, and indexes captions", () => {
  const first = appendMediaAssetToNotes([], {
    kind: "video",
    src: "/api/projects/p1/files?path=rollout.mp4",
    name: "rollout.mp4",
    caption: "Scene 1 240Hz 成功轨迹",
  });
  assert.equal(first.duplicate, false);
  assert.equal(first.targetNote.id, MEDIA_ASSET_NOTE_ID);
  assert.equal(first.notes.length, 1);
  assert.ok(first.targetNote.blocks.some((b) => b.type === "mediaAsset" && b.props?.kind === "video"));

  const dup = appendMediaAssetToNotes(first.notes, {
    kind: "video",
    src: "/api/projects/p1/files?path=rollout.mp4",
    name: "rollout.mp4",
  });
  assert.equal(dup.duplicate, true);
  assert.equal(unk(dup.targetNote.blocks.length), first.targetNote.blocks.length);

  const img = appendMediaAssetToNotes(first.notes, {
    kind: "image",
    src: "/api/projects/p1/files?path=loss.png",
    name: "loss.png",
    caption: "收敛曲线对比",
  });
  assert.equal(img.duplicate, false);
  assert.equal(unk(img.targetNote.blocks.length), first.targetNote.blocks.length + 1);

  const found = searchKnowledgeNotes(img.notes, "240Hz");
  assert.equal(found.length, 1);
  assert.equal(found[0].note.id, MEDIA_ASSET_NOTE_ID);
});

void test("widgetTypes validates component ids and builds themed sandboxed srcDoc", () => {
  assert.equal(isValidComponentId("metric-bar"), true);
  assert.equal(isValidComponentId("exp_tracker_2"), true);
  assert.equal(isValidComponentId("../evil"), false);
  assert.equal(isValidComponentId("UpperCase"), false);
  assert.equal(Array.isArray(STARTER_COMPONENTS), true);

  const doc = buildWidgetSrcDoc({
    code: "<div>ok</div>",
    dark: true,
    themeVars: { "--bg": "#111", "--text": "#eee" },
    initialProps: { title: "Demo </script> safe" },
    editable: true,
    instanceId: "inst-1",
  });
  assert.ok(doc.includes('data-theme="dark"'));
  assert.ok(doc.includes("window.orxWidget"));
  assert.ok(doc.includes("<\\/script>"));
});

void test("paperCard blocks are indexed in search, outline, and LaTeX export", () => {
  const blocks = [
    {
      id: "p1",
      type: "paperCard",
      props: {
        paperId: "2303.04137",
        title: "Diffusion Policy: Visuomotor Policy Learning via Action Diffusion",
        authors: "Cheng Chi et al.",
        url: "https://www.alphaxiv.org/abs/2303.04137",
        collapsed: true,
        activeTab: "ai",
        userNote: "沉淀结论：Receding-horizon action chunking 显著降低抖动。",
      },
    },
  ];
  const plain = extractBlocksPlainText(blocks);
  assert.ok(plain.includes("Diffusion Policy"));
  assert.ok(plain.includes("Receding-horizon"));

  const outline = extractNoteOutline(blocks);
  assert.equal(outline.length, 1);
  assert.equal(outline[0].kind, "paper");
  assert.ok(outline[0].title.includes("Diffusion Policy"));

  const { notes } = createKnowledgeNote([], { id: "n_p", title: "Literature", blocks });
  assert.equal(searchKnowledgeNotes(notes, "抖动").length, 1);

  const tex = exportNoteToLatex(notes[0]);
  assert.ok(tex.includes("\\subsection{Diffusion Policy"));
  assert.ok(tex.includes("Receding-horizon"));
});

void test("buildNoteShareBundle, parseNoteShareBundle, and exportNoteToLatex support academic collaboration", () => {
  const { created } = createKnowledgeNote([], {
    id: "n_latex",
    title: "Super-Expert RL Ablations",
    tags: ["rl", "ablation"],
    blocks: [
      { id: "h1", type: "heading", props: { level: 1 }, content: "Method" },
      { id: "m1", type: "math", props: { latex: "J(\\pi) = \\mathbb{E}[R]" } },
      { id: "f1", type: "mediaAsset", props: { kind: "image", src: "/plot.png", name: "plot.png", caption: "Pass rate gain" } },
      { id: "w1", type: "widget", props: { componentId: "metric-bar", propsJson: "{}" } },
    ],
  });
  const withComment = {
    ...created,
    comments: [{ id: "c1", author: "Alice", text: "Check seed variance", createdAt: 1000 }],
  };
  const bundle = buildNoteShareBundle(withComment, [
    { manifest: { id: "metric-bar", name: "Metric" }, code: "<div>m</div>" },
    { manifest: { id: "unused-comp", name: "Unused" }, code: "<div>u</div>" },
  ]);
  assert.equal(bundle.components.length, 1);
  assert.equal(bundle.components[0].manifest.id, "metric-bar");

  const parsed = parseNoteShareBundle(JSON.stringify(bundle));
  assert.equal(parsed.note.title, "Super-Expert RL Ablations");
  assert.equal(parsed.note.comments?.length, 1);
  assert.notEqual(parsed.note.id, "n_latex");

  const tex = exportNoteToLatex(withComment);
  assert.ok(tex.includes("\\documentclass"));
  assert.ok(tex.includes("\\section{Method}"));
  assert.ok(tex.includes("J(\\pi) = \\mathbb{E}[R]"));
  assert.ok(tex.includes("\\caption{Pass rate gain}"));
  assert.ok(tex.includes("Check seed variance"));
});

void test("paperCitation inline badge, AI summary, and 4-element academic digest work end-to-end", () => {
  const md = [
    "# Overview",
    "SoL-Pi recursively scales auto-research loops for efficient agent harness optimization.",
    "## Motivation & Problem",
    "However, existing agent harnesses suffer from manual prompt tuning bottlenecks and fragile multi-step coordination.",
    "## Method",
    "We propose a recursive self-improving loop that synthesizes, benchmarks, and prunes harness topologies.",
    "## Experimental Results",
    "SoL-Pi outperforms strong baselines by +18.4% pass rate across 6 agentic benchmarks.",
  ].join("\n");

  const paper = {
    paperId: "2503.12345",
    title: "SoL-Pi: Recursively Scaling Auto-Research Loops",
    url: "https://alphaxiv.org/abs/2503.12345",
  };
  const digest = extractPaperAcademicDigest(md, paper.title);
  assert.ok(digest.summary.includes("SoL-Pi"));
  assert.ok(digest.problem.includes("bottlenecks"));
  assert.ok(digest.method.includes("recursive"));
  assert.ok(digest.results.includes("18.4%"));

  const sumBlocks = buildSummaryNoteBlocks(paper, digest.summary);
  assert.equal(sumBlocks.length, 1);
  assert.equal(sumBlocks[0].type, "callout");

  const fourBlocks = buildFourElementsNoteBlocks(paper, digest);
  assert.equal(fourBlocks.length, 1);
  assert.equal(fourBlocks[0].type, "toggleListItem");
  assert.equal(fourBlocks[0].children?.length, 4);

  const { notes } = createKnowledgeNote([], {
    id: "n_cite",
    title: "Citation Check",
    blocks: [
      {
        id: "p_cite",
        type: "paragraph",
        content: [
          { type: "text", text: "See ", styles: {} },
          { type: "paperCitation", props: paper },
        ],
      },
      ...fourBlocks,
    ],
  });
  assert.equal(searchKnowledgeNotes(notes, "2503.12345").length, 1);
  assert.equal(searchKnowledgeNotes(notes, "18.4%").length, 1);
  const tex = exportNoteToLatex(notes[0]);
  assert.ok(tex.includes("\\href{https://alphaxiv.org/abs/2503.12345}{[2503.12345]"));
});

void test("blockHierarchyHelpers indents, outdents, and moves custom blocks cleanly", () => {
  const initial = [
    { id: "c1", type: "chatEmbed", props: { collapsed: true }, children: [] },
    { id: "w1", type: "widget", props: { componentId: "metric-bar" }, children: [] },
    { id: "w2", type: "widget", props: { componentId: "bookmark-tabs" }, children: [] },
  ];
  const info0 = getBlockHierarchyInfo(initial, "w1");
  assert.equal(info0?.depth, 0);
  assert.equal(info0.canIndent, true);
  assert.equal(info0.canOutdent, false);

  const indented = indentBlockInTree(initial, "w1");
  assert.equal(indented.changed, true);
  assert.equal(indented.blocks[0].props?.collapsed, false);
  assert.equal(indented.blocks[0].children?.length, 1);
  assert.equal(getBlockHierarchyInfo(indented.blocks, "w1")?.depth, 1);
  assert.equal(getBlockHierarchyInfo(indented.blocks, "w1")?.canOutdent, true);

  const outdented = outdentBlockInTree(indented.blocks, "w1");
  assert.equal(outdented.changed, true);
  assert.equal(outdented.blocks.length, 3);
  assert.equal(outdented.blocks[1].id, "w1");

  const movedDown = moveBlockInTree(outdented.blocks, "w1", "down");
  assert.equal(movedDown.blocks[2].id, "w1");
});

void test("parseSocialShareInput, upgradeStandalonePaperParagraphs, and bookmark-tabs starter work", () => {
  const xhs = parseSocialShareInput(
    "62 【双臂灵巧手叠衣服真机实测！丝滑无倍速】 😆 http://xhslink.com/a/xyz987 复制本条信息，打开【小红书】App查看精彩内容！",
  );
  assert.equal(xhs?.platform, "xiaohongshu");
  assert.equal(xhs.platformLabel, "小红书");
  assert.ok(xhs.extractedTitle.includes("双臂灵巧手叠衣服真机实测"));
  assert.equal(xhs.url, "http://xhslink.com/a/xyz987");

  const bili = parseSocialShareInput("【Diffusion Policy 真机串讲】 https://www.bilibili.com/video/BV1xx411c7mD");
  assert.equal(bili?.platform, "bilibili");
  assert.ok(bili.embedVideoUrl?.includes("BV1xx411c7mD"));

  const upgraded = upgradeStandalonePaperParagraphs([
    {
      id: "legacy_sol",
      type: "paragraph",
      content: [
        {
          type: "link",
          href: "https://www.alphaxiv.org/abs/2609.20519",
          content: [{ type: "text", text: "@SoL-Pi: Recursively Scaling Auto-Research Loops", styles: {} }],
        },
        { type: "text", text: " ", styles: {} },
      ],
      children: [],
    },
  ]);
  assert.equal(upgraded.changed, true);
  assert.equal(upgraded.blocks[0].type, "paperCard");
  assert.equal(upgraded.blocks[0].props?.paperId, "2609.20519");

});

void test("WeakMap block derivation cache and debounced localStorage persistence stay consistent", () => {
  const blocks = [
    { id: "h1", type: "heading", props: { level: 2 }, content: "Cached Section" },
    { id: "p1", type: "paragraph", content: " Diffusion Policy achieves stable visuomotor control " },
  ];
  const { notes } = createKnowledgeNote([], { id: "n_cache", title: "Perf Cache", blocks });

  // First & second calls hit WeakMap without diverging
  const outline1 = extractNoteOutline(notes[0].blocks);
  const outline2 = extractNoteOutline(notes[0].blocks);
  assert.strictEqual(unk(outline1), outline2);
  assert.deepEqual(unk(countNoteStats(notes[0].blocks)), countNoteStats(notes[0].blocks));
  assert.equal(searchKnowledgeNotes(notes, "visuomotor").length, 1);

  // Updating blocks creates a new array reference -> fresh derivation immediately
  const updated = updateKnowledgeNote(notes, "n_cache", {
    blocks: [{ id: "p2", type: "paragraph", content: "Flow Matching policy replaces DDPM" }],
  });
  assert.equal(searchKnowledgeNotes(updated, "visuomotor").length, 0);
  assert.equal(searchKnowledgeNotes(updated, "Flow Matching").length, 1);

  // Verify debounced localStorage save & flush semantics
  /** @type {Map<string, string>} */
  const store = new Map();
  // happy-dom (tests/register.mjs) exposes localStorage as a getter, so redefine the property.
  const prevStorage = Object.getOwnPropertyDescriptor(globalThis, "localStorage");
  Object.defineProperty(globalThis, "localStorage", {
    configurable: true,
    writable: true,
    value: {
      /** @param {string} k */
      getItem: (k) => store.get(k) ?? null,
      /**
       * @param {string} k
       * @param {string} v
       */
      setItem: (k, v) => store.set(k, v),
      /** @param {string} k */
      removeItem: (k) => store.delete(k),
    },
  });
  try {
    scheduleSaveKnowledgeNotes(updated, 5000);
    assert.equal(store.size, 0, "debounced save should not write synchronously");
    flushScheduledNotesSave();
    assert.equal(loadKnowledgeNotes()[0].id, "n_cache");
    assert.ok(extractBlocksPlainText(loadKnowledgeNotes()[0].blocks).includes("Flow Matching"));

    // Immediate saveKnowledgeNotes cancels any pending older scheduled snapshot
    const newer = updateKnowledgeNote(updated, "n_cache", { title: "Immediate Wins" });
    scheduleSaveKnowledgeNotes(updated, 5000);
    saveKnowledgeNotes(newer);
    flushScheduledNotesSave();
    assert.equal(loadKnowledgeNotes()[0].title, "Immediate Wins");
  } finally {
    if (prevStorage) Object.defineProperty(globalThis, "localStorage", prevStorage);
    else delete globalThis.localStorage;
  }

  assert.equal(Array.isArray(getCoreNativeComponents()), true);
});

void test("noteHistoryStore fingerprints, auto-snapshot throttling, line diff, and smallText work accurately", () => {
  const { notes } = createKnowledgeNote([], { id: "n_hist", title: "Title" });
  const toggled = updateKnowledgeNote(notes, "n_hist", { smallText: true, fullWidth: true });
  assert.equal(toggled[0].smallText, true);
  assert.equal(toggled[0].fullWidth, true);

  const b1 = [{ id: "a", type: "paragraph", content: "Line 1" }];
  const b2 = [{ id: "a", type: "paragraph", content: "Line 1" }, { id: "b", type: "paragraph", content: "Line 2" }];
  const h1 = computeNoteContentFingerprint("Title", b1);
  const h1Same = computeNoteContentFingerprint("Title", b1);
  const h2 = computeNoteContentFingerprint("Title", b2);
  assert.equal(unk(h1), h1Same);
  assert.notEqual(h1, h2);

  assert.equal(
    shouldCaptureAutoSnapshot(null, { ts: 1000, contentHash: h1, chars: 6, blockCount: 1, source: "auto" }),
    true,
  );
  assert.equal(
    shouldCaptureAutoSnapshot(
      { ts: 1000, contentHash: h1, chars: 6, blockCount: 1 },
      { ts: 999_000, contentHash: h1, chars: 6, blockCount: 1, source: "auto" },
    ),
    false,
  );
  assert.equal(
    shouldCaptureAutoSnapshot(
      { ts: 1000, contentHash: h1, chars: 6, blockCount: 1 },
      { ts: 10_000, contentHash: h2, chars: 12, blockCount: 2, source: "auto" },
    ),
    false,
  );
  assert.equal(
    shouldCaptureAutoSnapshot(
      { ts: 1000, contentHash: h1, chars: 6, blockCount: 1 },
      { ts: 10_000, contentHash: h2, chars: 12, blockCount: 2, source: "manual" },
    ),
    true,
  );
  assert.equal(
    shouldCaptureAutoSnapshot(
      { ts: 1000, contentHash: h1, chars: 6, blockCount: 1 },
      { ts: 1000 + 130_000, contentHash: h2, chars: 12, blockCount: 2, source: "auto" },
    ),
    true,
  );

  const diff = computeLineDiff("alpha\nbeta\ngamma", "alpha\nbeta2\ngamma\ndelta");
  assert.ok(diff.some((r) => r.kind === "same" && r.text === "alpha"));
  assert.ok(diff.some((r) => r.kind === "del" && r.text === "beta"));
  assert.ok(diff.some((r) => r.kind === "add" && r.text === "beta2"));
  assert.ok(diff.some((r) => r.kind === "add" && r.text === "delta"));

  // ResizeObserver heightPx / collapsed UI toggles must NOT alter content fingerprint or spam snapshots
  const w1 = [{ id: "w1", type: "widget", props: { componentId: "video-storyboard", heightPx: 412, collapsed: false } }];
  const w2 = [{ id: "w1", type: "widget", props: { componentId: "video-storyboard", heightPx: 413, collapsed: true } }];
  assert.equal(unk(computeNoteContentFingerprint("Title", w1)), computeNoteContentFingerprint("Title", w2));

  // Manual & restore-backup milestones stay protected when auto snapshots roll over maxVersions
  const pruned = pruneNoteHistoryVersions(
    [
      { id: "a1", noteId: "n1", ts: 4, source: "auto", title: "T", blocks: [], chars: 1, blockCount: 1, contentHash: "1" },
      { id: "a2", noteId: "n1", ts: 3, source: "auto", title: "T", blocks: [], chars: 1, blockCount: 1, contentHash: "2" },
      { id: "a3", noteId: "n1", ts: 2, source: "auto", title: "T", blocks: [], chars: 1, blockCount: 1, contentHash: "3" },
      { id: "m1", noteId: "n1", ts: 1, source: "restore-backup", label: "Protected", title: "T", blocks: [], chars: 1, blockCount: 1, contentHash: "4" },
    ],
    3,
  );
  assert.equal(pruned.length, 3);
  assert.equal(pruned.some((v) => v.id === "m1"), true);
});

void test("topbarConfig drag reorder, pin from menu, remove, and compact Copy2AI output work", () => {
  const base = [...DEFAULT_TOPBAR_ACTIONS];
  assert.equal(isCustomTopbarActions(base), false);

  // Reorder existing item
  const reordered = reorderTopbarActions(base, "fullWidth", "copy2ai", "before");
  assert.equal(reordered[0], "fullWidth");
  assert.equal(reordered[1], "copy2ai");
  assert.equal(isCustomTopbarActions(reordered), true);

  // Drag new action from `⋯` menu into topbar
  const pinned = reorderTopbarActions(reordered, "history", "copy2ai", "after");
  assert.equal(pinned[2], "history");
  assert.equal(unk(pinned.length), base.length + 1);

  // Drag topbar action out to remove
  const removed = removeTopbarAction(pinned, "webClip");
  assert.equal(removed.includes("webClip"), false);

  // Compact Copy2AI payload stays 3-4 lines with zero bloated prose
  const compact = buildCompactCopy2AiText({
    title: "Test Note",
    noteId: "note_123",
    notesStateFile: "/tmp/notes.json",
    mcpServerPath: "/tmp/mcp-server.mjs",
    mountedRefs: ["widget:w1(metric-bar)"],
  });
  const lines = compact.split("\n");
  assert.equal(lines.length, 4);
  assert.ok(lines[0].includes("note_123"));
  assert.ok(lines[2].includes("mcp-server.mjs"));
  assert.ok(lines[3].includes("widget:w1(metric-bar)"));
});

void test("notesIndex resolves noteLink / orx-note / wikilinks incrementally with backlinks, unlinked mentions, tasks, and local BFS graph", () => {
  assert.deepEqual(parseWikiLinkSpec("RL 笔记#实验|RL"), {
    target: "RL 笔记",
    anchor: "实验",
    display: "RL",
  });

  const notes = [
    {
      id: "n_a",
      title: "主实验总览",
      folderId: "f1",
      updatedAt: 100,
      tags: ["exp"],
      blocks: [
        {
          id: "b_a1",
          type: "paragraph",
          content: [
            { type: "text", text: "参考 " },
            { type: "noteLink", props: { noteId: "n_b", raw: "奖励设计", anchor: "", display: "奖励设计" } },
            { type: "text", text: " 以及 [[待办草稿]]" },
          ],
          children: [],
        },
        {
          id: "b_a2",
          type: "checkListItem",
          props: { checked: false },
          content: [{ type: "text", text: "补充消融表" }],
          children: [],
        },
      ],
    },
    {
      id: "n_b",
      title: "奖励设计",
      folderId: "f1",
      updatedAt: 100,
      tags: [],
      blocks: [
        {
          id: "b_b1",
          type: "paragraph",
          content: [{ type: "text", text: "这里提到了 主实验总览 但还没加链接" }],
          children: [],
        },
      ],
    },
    {
      id: "n_c",
      title: "奖励设计",
      folderId: "f2",
      updatedAt: 100,
      tags: [],
      blocks: [],
    },
  ];

  // Same-folder priority tie-breaker
  const resolvedSameFolder = resolveNoteLink("奖励设计", notes, "f1");
  assert.equal(resolvedSameFolder?.id, "n_b");

  const idx1 = buildNotesIndex(notes);
  assert.equal(idx1.resolved.n_a.n_b, 1);
  assert.equal(idx1.unresolved.n_a["待办草稿"], 1);
  assert.equal(idx1.backlinks.n_b.length, 1);
  assert.equal(idx1.backlinks.n_b[0].sourceNoteId, "n_a");
  assert.deepEqual(unk(idx1.orphans), ["n_c"]);
  assert.equal(idx1.tasks.length, 1);
  assert.equal(idx1.tasks[0].checked, false);

  // Incremental reuse keeps exact same NoteIndexEntry reference for untouched notes
  const idx2 = buildNotesIndex(notes, idx1);
  assert.equal(unk(idx2.entries.n_a), idx1.entries.n_a);
  assert.equal(unk(idx2.entries.n_b), idx1.entries.n_b);

  // Unlinked mention detection
  const mentions = findUnlinkedMentions(notes[0], idx1);
  assert.equal(mentions.length, 1);
  assert.equal(mentions[0].sourceNoteId, "n_b");

  // Local 1-hop BFS graph around n_a includes n_b + unresolved node, excludes orphan n_c
  const localGraph = buildKnowledgeGraph(idx1, { centerNoteId: "n_a", depth: 1, includeUnresolved: true });
  assert.ok(localGraph.nodes.some((n) => n.id === "n_a" && n.isCenter));
  assert.ok(localGraph.nodes.some((n) => n.id === "n_b"));
  assert.ok(localGraph.nodes.some((n) => n.unresolved && n.label === "待办草稿"));
  assert.equal(localGraph.nodes.some((n) => n.id === "n_c"), false);

  // Full-text search and LaTeX export must preserve inline noteLink chips
  const searchHits = searchKnowledgeNotes(notes, "奖励设计");
  assert.ok(searchHits.some((h) => h.note.id === "n_a"), "searchKnowledgeNotes must index noteLink chip labels");
  const latexOut = exportNoteToLatex(notes[0]);
  assert.ok(latexOut.includes("奖励设计"), "exportNoteToLatex must include noteLink label");
});

void test("Notion block action helpers: deep links, recursive duplicate clone, labels, comments & Copy-Block-to-AI", () => {
  // 1. Deep block links (`orx-note://<noteId>#<blockId>`)
  const link = buildBlockDeepLink("note_alpha", "blk_42");
  assert.equal(link, "orx-note://note_alpha#blk_42");
  assert.deepEqual(parseInternalNoteLink(link), { noteId: "note_alpha", blockId: "blk_42" });
  assert.deepEqual(parseInternalNoteLink("orx-note://note_alpha"), { noteId: "note_alpha", blockId: null });
  assert.equal(parseInternalNoteLink("https://example.com"), null);
  assert.equal(parseInternalNoteLink("orx-note://"), null);

  // 1b. Component warehouse links (`orx-notes://components/<kind>/<id>`)
  assert.equal(buildComponentLink("native", "chat-embed"), "orx-notes://components/native/chat-embed");
  assert.equal(buildComponentLink("widget", "metric-bar"), "orx-notes://components/widget/metric-bar");
  assert.deepEqual(parseComponentLink("orx-notes://components/native/chat-embed"), {
    kind: "native",
    id: "chat-embed",
  });
  assert.deepEqual(parseComponentLink("orx-notes://components/widget/metric-bar"), {
    kind: "widget",
    id: "metric-bar",
  });
  assert.equal(parseComponentLink("orx-notes://components/chat-embed"), null);
  assert.equal(parseComponentLink("orx-notes://components/native/Chat_Embed"), null);
  assert.equal(parseComponentLink("orx-notes://components/widget/"), null);
  assert.equal(parseComponentLink("orx-note://note_alpha"), null);

  // 2. Recursive duplicate clone strips every nested `id` while preserving props/content/children
  const original = {
    id: "blk_parent",
    type: "heading",
    props: { level: 2, isToggleable: true, textColor: "purple" },
    content: [{ type: "text", text: "A6000实战" }],
    children: [
      {
        id: "blk_child_1",
        type: "paragraph",
        props: { backgroundColor: "yellow" },
        content: [{ type: "text", text: "吞吐 159.22 tok/s" }],
        children: [
          {
            id: "blk_grandchild",
            type: "checkListItem",
            props: { checked: true },
            content: [{ type: "text", text: "开启内置 MTP" }],
            children: [],
          },
        ],
      },
    ],
  };

  const cloned = cloneBlockForDuplicate(original);
  assert.equal("id" in cloned, false);
  assert.equal("id" in cloned.children[0], false);
  assert.equal("id" in cloned.children[0].children[0], false);
  assert.equal(cloned.props.textColor, "purple");
  assert.equal(cloned.children[0].props.backgroundColor, "yellow");
  // Mutating clone must never affect original
  cloned.props.textColor = "red";
  assert.equal(original.props.textColor, "purple");

  // 3. Labels, previews, word/char stats, tree lookup & surgical Copy-Block-to-AI
  assert.equal(getBlockTypeLabel(original), "折叠标题 2");
  assert.equal(getBlockTypeLabel({ type: "toggleListItem" }), "折叠列表");
  assert.equal(getBlockTypeLabel({ type: "paperCard" }), "文献卡");
  assert.equal(extractBlockShortPreview(original), "A6000实战");
  assert.equal(findBlockInTree([original], "blk_grandchild")?.type, "checkListItem");

  const stats = countBlockWordsAndChars(original);
  assert.ok(stats.chars >= 15);
  assert.ok(stats.words >= 5);

  const aiSnippet = buildBlockCopy2AiText({
    noteTitle: "Qwen 实战记录",
    noteId: "note_qwen",
    block: original,
    notesStateFile: "/tmp/notes-state.json",
  });
  assert.ok(aiSnippet.includes("noteId=note_qwen"));
  assert.ok(aiSnippet.includes("blockId=blk_parent"));
  assert.ok(aiSnippet.includes("A6000实战"));

  // 4. Block-level comments persist `blockId` and `blockPreview` cleanly through normalization & share bundle
  const normalized = normalizeKnowledgeNote({
    id: "note_cmt",
    title: "审阅笔记",
    folderId: null,
    blocks: [original],
    comments: [
      {
        id: "cmt_1",
        author: "导师",
        text: "这里补一下双卡显存占用对比",
        createdAt: 1700000000000,
        resolved: false,
        blockId: "blk_parent",
        blockPreview: "A6000实战",
      },
    ],
    updatedAt: 1700000000000,
  });
  assert.equal(normalized?.comments?.length, 1);
  assert.equal(normalized.comments[0].blockId, "blk_parent");
  assert.equal(normalized.comments[0].blockPreview, "A6000实战");

  const bundle = buildNoteShareBundle(normalized, []);
  const roundtripped = parseNoteShareBundle(JSON.stringify(bundle));
  assert.equal(roundtripped.note.comments?.[0].blockId, "blk_parent");
  assert.equal(roundtripped.note.comments[0].blockPreview, "A6000实战");
});

void test("switching after trashing the active note opens a legacy nested table without changing the source", () => {
  const table = { id: "old", type: "table" };
  const section = { id: "group", type: "toggleListItem", children: [table] };
  const original = { id: "existing", blocks: [section, { id: "after", type: "paragraph", content: "kept" }] };
  const notes = softDeleteKnowledgeNote([{ id: "temporary", blocks: [] }, original], "temporary");
  const [next] = getActiveNotes(notes);
  const prepared = prepareEditorTables(next.blocks);
  const editor = BlockNoteEditor.create({ initialContent: prepared });
  assert.equal(editor.getBlock("old").content.type, "tableContent");
  assert.equal(firstInlineObj(editor.getBlock("after")).text, "kept");
  assert.equal(unk(prepareEditorTables(prepared)), prepared);
  assert.equal(next.blocks[0], section);
  assert.deepEqual(table, { id: "old", type: "table" });
  const serializedBlocks = asArr(parseJsonObj(serializeCompactNote(next)).blocks);
  assert.equal(asObj(asArr(asObj(serializedBlocks[0]).children)[0]).content, undefined);
  assert.equal(getTrashedNotes(notes)[0].id, "temporary");
});

void test("saving and reopening a nested table keeps cell edits, formatting and column widths", () => {
  const content = {
    type: "tableContent",
    columnWidths: [140, 220],
    headerRows: 1,
    rows: [
      { cells: ["Trial", "Score"] },
      { cells: [[{ type: "text", text: "First", styles: { bold: true } }], "9"] },
    ],
  };
  const table = { id: "scores", type: "table", content };
  const note = { id: "demo", blocks: [{ id: "section", type: "toggleListItem", children: [table] }] };
  const read = () => asArr(parseJsonObj(serializeCompactNote(note)).blocks);
  assert.deepEqual(asObj(asArr(asObj(read()[0]).children)[0]).content, content);
  content.rows[1].cells[1] = "10";
  const saved = read();
  assert.deepEqual(asObj(asArr(asObj(saved[0]).children)[0]).content, content);
  const editor = BlockNoteEditor.create({ initialContent: saved });
  const reopened = asObj(editor.getBlock("scores").content);
  assert.deepEqual(reopened.columnWidths, content.columnWidths);
  const reopenedRows = asArr(reopened.rows);
  const reopenedRow1Cells = asArr(asObj(reopenedRows[1]).cells);
  assert.equal(asObj(firstInlineObj(reopenedRow1Cells[0]).styles).bold, true);
  assert.equal(firstInlineObj(reopenedRow1Cells[1]).text, "10");
});

void test("pruneBlockDefaults and upgraded Block Copy2AI work end-to-end", () => {
  // 1. Default prop pruning strips BlockNote boilerplate while keeping custom formatting & media src
  const verboseBlock = {
    id: "blk_bug",
    type: "toggleListItem",
    props: { backgroundColor: "default", textColor: "default", textAlignment: "left" },
    content: [{ type: "text", text: "bug", styles: {} }],
    children: [
      {
        id: "blk_p",
        type: "paragraph",
        props: { backgroundColor: "default", textColor: "red", textAlignment: "left" },
        content: [{ type: "text", text: "默认列表，导图可选", styles: { bold: true } }],
        children: [],
      },
      {
        id: "blk_img",
        type: "mediaAsset",
        props: {
          kind: "image",
          src: "/__notes/assets/asset_demo_1.png",
          linkUrl: "",
          platform: "",
          summary: "",
          caption: "",
          widthPx: 0,
        },
        children: [],
      },
    ],
  };

  const table = { id: "blk_table", type: "table", content: { type: "tableContent", rows: [{ cells: ["value"] }] } };
  verboseBlock.children.push(table);
  const pruned = pruneBlockDefaults(verboseBlock);
  assert.equal(pruned.props, undefined, "all-default props object should be omitted");
  assert.equal(firstInlineObj(pruned).styles, undefined, "empty styles {} should be omitted");
  const prunedChildren = asArr(pruned.children);
  assert.deepEqual(asObj(prunedChildren[0]).props, { textColor: "red" }, "non-default textColor must survive");
  assert.deepEqual(firstInlineObj(prunedChildren[0]).styles, { bold: true }, "non-empty bold style must survive");
  assert.equal(asObj(prunedChildren[0]).children, undefined, "empty children [] should be omitted");
  assert.deepEqual(asObj(prunedChildren[1]).props, { kind: "image", src: "/__notes/assets/asset_demo_1.png" });

  // 2. Upgraded Block Copy2AI includes recursive subtree + resolved absolute disk path + CLI command
  assert.equal(
    resolveNoteAssetAbsPath("/__notes/assets/asset_demo_1.png", "/tmp/orx/notion-notes-dev.json"),
    "/tmp/orx/notes-assets/asset_demo_1.png",
  );
  const compactOutline = formatBlockSubtreeCompact(verboseBlock, {
    notesStateFile: "/tmp/orx/notion-notes-dev.json",
  });
  assert.ok(compactOutline.includes("[toggle] bug"));
  assert.ok(compactOutline.includes("[p] 默认列表，导图可选"));
  assert.ok(compactOutline.includes("[img] /tmp/orx/notes-assets/asset_demo_1.png"));

  const copyPayload = buildBlockCopy2AiText({
    noteTitle: "openresearch note",
    noteId: "note_demo",
    block: verboseBlock,
    notesStateFile: "/tmp/orx/notion-notes-dev.json",
  });
  assert.ok(copyPayload.includes("Ref: orx-note://note_demo#blk_bug"));
  assert.ok(copyPayload.includes("/tmp/orx/notes-assets/asset_demo_1.png"));
  assert.ok(copyPayload.includes("CLI: orx-note read orx-note://note_demo#blk_bug"));
});

void test("notesSearch CJK ranking and Soft-Delete Trash work cleanly", () => {
  const { notes: s1, created: n1 } = createKnowledgeNote([], { title: "Exp A" });
  const { notes: s2, created: n2 } = createKnowledgeNote(s1, { title: "Exp B" });
  void n1;
  const afterTrash = softDeleteKnowledgeNote(s2, n2.id, 999);
  assert.equal(getActiveNotes(afterTrash).length, 1);
  assert.equal(getTrashedNotes(afterTrash).length, 1);
  const afterRestore = restoreKnowledgeNote(afterTrash, n2.id);
  assert.equal(getTrashedNotes(afterRestore).length, 0);
  assert.equal(emptyNotesTrash(afterTrash).length, 1);

  // CJK tokenization & ranked search across props + blocks
  const toks = tokenizeSearchQuery("量化加速 实战");
  assert.ok(toks.length >= 2);
  const hits = searchNotesRanked(
    [
      {
        id: "n_zh",
        title: "Qwen4 量化加速",
        folderId: null,
        tags: ["gpu"],
        props: { gpu: "A6000-48G" },
        blocks: [{ id: "b1", type: "paragraph", content: [{ type: "text", text: "实战吞吐提升 2.3x" }] }],
        updatedAt: Date.now(),
      },
    ],
    "量化 实战",
  );
  assert.equal(hits.length, 1);
  assert.equal(hits[0].matchedBlockId, "b1");
});

void test("an incoming snapshot preserves local note creation and a new task list", () => {
  /**
   * @param {string} id
   * @param {string} content
   */
  const paragraph = (id, content) => ({ id, type: "paragraph", content });
  const first = paragraph("first", "Before");
  const second = paragraph("second", "Original");
  const { created: baseline } = createKnowledgeNote([], {
    id: "existing", title: "Original title", blocks: [first, second],
  });
  const taskList = {
    id: "new-task-list", type: "widget",
    props: { componentId: "bug-ledger", propsJson: "{}" },
  };
  const { created: newNote } = createKnowledgeNote([], { id: "new", title: "New draft" });
  const local = { ...baseline, blocks: [first, taskList, second] };
  const remoteSecond = paragraph("second", "Remote edit");
  const remote = { ...baseline, title: "Remote title", blocks: [first, remoteSecond] };
  const merged = rebasePendingNotes([baseline], [newNote, local], [remote]);
  assert.equal(unk(merged[0]), newNote);
  assert.equal(merged[1].title, "Remote title");
  assert.deepEqual(merged[1].blocks, [first, taskList, remoteSecond]);
  const deleted = [newNote];
  assert.equal(unk(rebasePendingNotes([baseline, newNote], [local, newNote], deleted)), deleted);
});

void test("incoming edits preserve pending text inside the same toggle or nested child", () => {
  /** @param {string} value */
  const text = (value) => [{ type: "text", text: value, styles: {} }];
  /**
   * @param {string} heading
   * @param {string} child
   */
  const toggle = (heading, child) => ({
    id: "toggle",
    type: "toggleListItem",
    content: text(heading),
    children: [
      { id: "child", type: "paragraph", content: text(child) },
      { id: "attachment", type: "image", props: { url: "/photo.png" } },
    ],
  });
  const { created: base } = createKnowledgeNote([], {
    id: "note", title: "Original", blocks: [toggle("Heading", "Child")],
  });
  const local = { ...base, blocks: [toggle("Heading local", "My child")] };
  const incoming = { ...base, title: "Remote", blocks: [toggle("Remote Heading", "Their child")] };
  const [merged] = rebasePendingNotes([base], [local], [incoming]);
  assert.equal(unk(merged.title), incoming.title);
  assert.equal(firstInlineObj(merged.blocks[0]).text, "Remote Heading local");
  assert.equal(firstInlineObj(asArr(merged.blocks[0].children)[0]).text, "My child");
  assert.deepEqual(merged.blocks[0].children[1], local.blocks[0].children[1]);
  assert.ok(merged.updatedAt > incoming.updatedAt);
});

void test("a refresh cannot delete a paragraph being edited, and remote moves keep unique IDs", () => {
  /**
   * @param {string} id
   * @param {string} content
   */
  const para = (id, content) => ({ id, type: "paragraph", content });
  /** @param {unknown[]} children */
  const parent = (children) => ({ id: "parent", type: "toggleListItem", content: "Section", children });
  const untouched = para("untouched", "Remove this");
  const moved = para("moved", "Move this elsewhere");
  const { created: base } = createKnowledgeNote([], {
    id: "note", title: "Note", blocks: [parent([para("draft", "Text"), moved]), untouched],
  });
  const draft = { ...base, blocks: [parent([para("draft", "Text being typed"), moved]), untouched] };
  const disk = { ...base, blocks: [moved] };
  const [result] = rebasePendingNotes([base], [draft], [disk]);
  assert.deepEqual(result.blocks, [parent([para("draft", "Text being typed")]), moved]);
});

void test("parentId cycle protection prevents self-parent and ancestor-descendant loops across create, update, delete, and load", () => {
  // 1. Self-parent stripped on normalize and create
  const selfNormalized = normalizeKnowledgeNote({
    id: "self_1",
    title: "Self",
    folderId: null,
    parentId: "self_1",
    blocks: [],
    updatedAt: 1,
  });
  assert.equal(selfNormalized?.parentId, null);

  let { notes } = createKnowledgeNote([], { id: "root", title: "Root", parentId: "root", folderId: "f1" });
  assert.equal(notes[0].parentId, null);
  ({ notes } = createKnowledgeNote(notes, { id: "child", title: "Child", parentId: "root" }));
  ({ notes } = createKnowledgeNote(notes, { id: "grand", title: "Grand", parentId: "child" }));

  // 2. Moving root under itself or under its own descendant is rejected cleanly
  const selfMove = updateKnowledgeNote(notes, "root", { parentId: "root" });
  assert.equal(selfMove.find((n) => n.id === "root")?.parentId, null);

  const descendantMove = updateKnowledgeNote(notes, "root", { folderId: "f2", parentId: "grand" });
  assert.equal(descendantMove.find((n) => n.id === "root")?.parentId, null);
  assert.equal(descendantMove.find((n) => n.id === "root")?.folderId, "f1");

  // Mixed patch applies valid title change while rejecting cyclic parentId
  const mixedPatch = updateKnowledgeNote(notes, "root", { title: "Root v2", parentId: "grand" });
  assert.equal(mixedPatch.find((n) => n.id === "root")?.title, "Root v2");
  assert.equal(mixedPatch.find((n) => n.id === "root")?.parentId, null);
  assert.deepEqual(unk(getNoteAncestors(mixedPatch, "grand").map((n) => n.id)), ["root", "child"]);

  // 3. Pre-corrupted cyclic graphs break ONLY one back-edge per cycle, preserving valid descendants
  const descX = createKnowledgeNote([], { id: "x", title: "X" }).created;
  const descY = createKnowledgeNote([], { id: "y", title: "Y" }).created;
  const cycA = createKnowledgeNote([], { id: "a", title: "A" }).created;
  const cycB = createKnowledgeNote([], { id: "b", title: "B" }).created;
  const cyclicWithDescendants = [
    { ...descX, parentId: "a" },
    { ...cycA, parentId: "b" },
    { ...cycB, parentId: "a" },
    { ...descY, parentId: "b" },
  ];
  const sanitized = sanitizeNoteParentCycles(cyclicWithDescendants);
  assert.equal(sanitized.find((n) => n.id === "x")?.parentId, "a", "valid descendant X must stay attached to A");
  assert.equal(sanitized.find((n) => n.id === "y")?.parentId, "b", "valid descendant Y must stay attached to B");
  const detachedCount = sanitized.filter((n) => n.parentId === null).length;
  assert.equal(detachedCount, 1, "only the single back-edge closing the cycle should be broken");
  for (const n of sanitized) {
    assert.ok(getNoteAncestors(sanitized, n.id).length < sanitized.length);
  }
  const afterDeleteInCycle = deleteKnowledgeNote(cyclicWithDescendants, "a");
  for (const n of afterDeleteInCycle) {
    assert.notEqual(n.parentId, n.id);
  }
});

void test("toggle first-line placeholder replacement and nested block deep-clone ID uniqueness prevent blank lines and ID collisions", () => {
  // 1. Newly created note assigns unique IDs to both starter toggle and its inner placeholder paragraph
  const { notes: initialNotes, created } = createKnowledgeNote([], { id: "n_tog", title: "Toggle Test" });
  const starterToggle = created.blocks[0];
  assert.equal(starterToggle.type, "toggleListItem");
  assert.ok(starterToggle.id && starterToggle.children?.[0]?.id);
  assert.notEqual(starterToggle.id, starterToggle.children[0].id);

  // Indenting a real block into an empty starter toggle replaces the blank placeholder paragraph (first-line write!)
  const blocksWithPara = [
    starterToggle,
    { id: "real_line", type: "paragraph", content: [{ type: "text", text: "First real line", styles: {} }], children: [] },
  ];
  const indentedIntoEmpty = indentBlockInTree(blocksWithPara, "real_line");
  assert.equal(indentedIntoEmpty.changed, true);
  assert.equal(indentedIntoEmpty.blocks[0].children?.length, 1, "placeholder should be replaced, not left blank on line 1");
  assert.equal(indentedIntoEmpty.blocks[0].children[0].id, "real_line");

  // Indenting a second block appends after the first real child
  const secondIndent = indentBlockInTree(
    [
      indentedIntoEmpty.blocks[0],
      { id: "second_line", type: "paragraph", content: [{ type: "text", text: "Second line", styles: {} }], children: [] },
    ],
    "second_line",
  );
  assert.deepEqual(secondIndent.blocks[0].children?.map((c) => c.id), ["real_line", "second_line"]);

  // 2. duplicateKnowledgeNote assigns fresh IDs to every nested block and remaps block-level comments
  const withNestedAndComments = updateKnowledgeNote(initialNotes, "n_tog", {
    blocks: [secondIndent.blocks[0]],
    comments: [
      { id: "c_orig", author: "Reviewer", text: "Check line 2", createdAt: 10, blockId: "second_line", blockPreview: "Second line" },
    ],
  });
  const dup = duplicateKnowledgeNote(withNestedAndComments, "n_tog", "n_tog_copy");
  assert.ok(dup.created);
  const origIds = new Set([
    secondIndent.blocks[0].id,
    ...secondIndent.blocks[0].children.map((c) => c.id),
  ]);
  const copyToggle = dup.created.blocks[0];
  assert.equal(origIds.has(copyToggle.id), false);
  for (const child of copyToggle.children ?? []) {
    assert.ok(child.id);
    assert.equal(origIds.has(child.id), false);
  }
  assert.equal(unk(dup.created.comments?.[0]?.blockId), copyToggle.children?.[1]?.id);

  // 3. Moving an ID-stripped cloneBlockForDuplicate subtree into another note assigns fresh searchable IDs
  const idlessClone = cloneBlockForDuplicate(secondIndent.blocks[0]);
  assert.equal("id" in idlessClone, false);
  const movedNotes = updateKnowledgeNote(dup.notes, "n_tog_copy", {
    blocks: [...dup.created.blocks, idlessClone],
  });
  const movedTarget = movedNotes.find((n) => n.id === "n_tog_copy");
  const appendedRoot = movedTarget?.blocks[1];
  assert.ok(appendedRoot?.id && appendedRoot.children?.[0]?.id && appendedRoot.children[1].id);
  const rankedHits = searchNotesRanked([movedTarget], "Second line");
  assert.equal(rankedHits.length, 1);
  assert.ok(rankedHits[0].matchedBlockId);
});

void test("QuotaExceededError safety in saveKnowledgeNotes and crash-safe pendingNoteEdits never throw on 300KB drafts", () => {
  /** @type {Map<string, string>} */
  const localMap = new Map();
  /** @type {Map<string, string>} */
  const sessionMap = new Map();
  let quotaBytes = 120_000; // strict 120 KB cap

  /** @param {Map<string, string>} backing */
  const makeQuotaStorage = (backing) => ({
    get length() {
      return backing.size;
    },
    /** @param {number} i */
    key: (i) => Array.from(backing.keys())[i] ?? null,
    /** @param {string} k */
    getItem: (k) => backing.get(k) ?? null,
    /** @param {string} k */
    removeItem: (k) => {
      backing.delete(k);
    },
    /**
     * @param {string} k
     * @param {string} v
     */
    setItem: (k, v) => {
      const str = v;
      let used = 0;
      for (const [ek, ev] of backing) {
        if (ek !== k) used += ek.length + ev.length;
      }
      if (used + k.length + str.length > quotaBytes) {
        const err = new DOMException("QuotaExceededError", "QuotaExceededError");
        throw err;
      }
      backing.set(k, str);
    },
  });

  const prevLocal = Object.getOwnPropertyDescriptor(globalThis, "localStorage");
  const prevSession = Object.getOwnPropertyDescriptor(globalThis, "sessionStorage");
  Object.defineProperty(globalThis, "localStorage", {
    configurable: true,
    writable: true,
    value: makeQuotaStorage(localMap),
  });
  Object.defineProperty(globalThis, "sessionStorage", {
    configurable: true,
    writable: true,
    value: makeQuotaStorage(sessionMap),
  });

  try {
    // 1. Pre-fill localStorage with 90 KB of offline history mirror; saving a 60 KB note evicts history and succeeds
    localMap.set("openresearch-notes-history:old_note", "h".repeat(90_000));
    const { notes: mediumNotes } = createKnowledgeNote([], {
      id: "n_med",
      title: "Medium Note",
      blocks: [
        {
          id: "tog_wrap",
          type: "toggleListItem",
          content: "Nested paper cache",
          children: [
            {
              id: "pc_1",
              type: "paperCard",
              props: { paperId: "2501.00001", title: "Cached Paper", fullTextCache: "F".repeat(55_000) },
            },
          ],
        },
      ],
    });
    saveKnowledgeNotes(mediumNotes);
    assert.equal(localMap.has("openresearch-notes-history:old_note"), false, "history mirror evicted on quota pressure");
    assert.equal(loadKnowledgeNotes()[0].id, "n_med");

    // 2. Tighten quota to 20 KB so fullTextCache inside nested toggle child must be stripped
    quotaBytes = 20_000;
    saveKnowledgeNotes(mediumNotes);
    const loadedStripped = loadKnowledgeNotes();
    assert.equal(loadedStripped[0].blocks[0].children?.[0]?.props?.fullTextCache, "");

    // 3. Huge 300 KB widget draft exceeding total quota never throws and stays readable in memory
    quotaBytes = 10_000;
    const hugeDraft = {
      ...mediumNotes[0],
      updatedAt: 500,
      blocks: [
        {
          id: "w_huge",
          type: "widget",
          props: { componentId: "bug-ledger", propsJson: JSON.stringify({ blob: "X".repeat(310_000) }) },
        },
      ],
    };
    assert.doesNotThrow(() => saveKnowledgeNotes([hugeDraft]));
    assert.equal(loadKnowledgeNotes()[0].blocks[0].id, "w_huge");

    const pending = new Map([["n_med", { baseline: mediumNotes[0], draft: hugeDraft }]]);
    assert.doesNotThrow(() => storePendingNoteEdits(pending));
    assert.equal(loadPendingNoteEdits().get("n_med")?.draft.blocks[0].id, "w_huge");

    // 4. Quota "draft-only" fallback on an existing note preserves the recovered draft through reload + rebase
    const existingBase = {
      ...mediumNotes[0],
      updatedAt: 100,
      blocks: [{ id: "b_large", type: "paragraph", content: [{ type: "text", text: "O".repeat(28_000), styles: {} }] }],
    };
    const existingDraft = {
      ...existingBase,
      updatedAt: 200,
      blocks: [{ id: "b_large", type: "paragraph", content: [{ type: "text", text: `EDITED:${  "E".repeat(28_000)}`, styles: {} }] }],
    };
    // Quota allows ~35 KB (draft alone fits, baseline+draft ~60 KB does not -> forces draft-only fallback!)
    quotaBytes = 35_000;
    const t0 = 1_700_000_000_000;
    storePendingNoteEdits(new Map([["n_med", { baseline: existingBase, draft: existingDraft }]]), t0);
    const reloadedQuotaDraft = loadPendingNoteEdits(t0 + 100);
    assert.equal(reloadedQuotaDraft.get("n_med")?.baseline, null);
    assert.equal(reloadedQuotaDraft.get("n_med")?.existingNote, true);
    const quotaRecovery = restorePendingNoteEdits(reloadedQuotaDraft, [], []);
    const quotaRebased = rebasePendingNotes(quotaRecovery.baseline, quotaRecovery.local, [existingBase]);
    assert.ok(
      String(firstInlineObj(quotaRebased[0].blocks[0]).text).startsWith("EDITED:"),
      "quota draft-only recovery must preserve edits to an existing note on reload",
    );

    // 5. Two-tab localStorage isolation: live Tab 2 neither steals nor wipes Tab 1's active draft,
    //    while graceful tab close (releasePendingNoteEditsForTab) or crash timeout lets Tab 2 adopt it.
    quotaBytes = 900_000;
    localMap.clear();
    sessionMap.clear();
    const tab1Pending = new Map([["n_med", { baseline: existingBase, draft: existingDraft }]]);
    storePendingNoteEdits(tab1Pending, t0);

    // Switch to Tab 2 (fresh sessionStorage -> new tabId) while Tab 1 is still live
    /** @type {Map<string, string>} */
    const tab2Session = new Map();
    Object.defineProperty(globalThis, "sessionStorage", {
      configurable: true,
      writable: true,
      value: makeQuotaStorage(tab2Session),
    });
    const tab2LoadedWhileLive = loadPendingNoteEdits(t0 + 1_000);
    assert.equal(tab2LoadedWhileLive.size, 0, "live peer tab must not steal Tab 1's active draft");
    // Tab 2 hydrates and flushes empty pendingEdits -> must NOT wipe Tab 1's localStorage entry!
    storePendingNoteEdits(new Map(), t0 + 1_100);
    assert.ok(localMap.has("openresearch-pending-note-edits-v1"), "Tab 2 must preserve Tab 1's crash-recovery journal");

    // Hard crash timeout (past LIVE_TAB_GRACE_MS) -> Tab 2 adopts Tab 1's orphaned draft
    const tab2AfterCrash = loadPendingNoteEdits(t0 + LIVE_TAB_GRACE_MS + 1);
    assert.equal(tab2AfterCrash.get("n_med")?.draft.updatedAt, 200);

    // Switch back to Tab 1 and simulate clean tab close (`releasePendingNoteEditsForTab`)
    Object.defineProperty(globalThis, "sessionStorage", {
      configurable: true,
      writable: true,
      value: makeQuotaStorage(sessionMap),
    });
    storePendingNoteEdits(tab1Pending, t0 + 2_000);
    releasePendingNoteEditsForTab();

    // Tab 2 opens immediately after Tab 1 closed -> adopts immediately without waiting for grace timeout
    Object.defineProperty(globalThis, "sessionStorage", {
      configurable: true,
      writable: true,
      value: makeQuotaStorage(tab2Session),
    });
    const tab2AfterClose = loadPendingNoteEdits(t0 + 2_050);
    assert.equal(tab2AfterClose.get("n_med")?.draft.updatedAt, 200);
    storePendingNoteEdits(new Map(), t0 + 2_100);
    assert.equal(localMap.has("openresearch-pending-note-edits-v1"), false);

    // 6. Sandboxed iframe SecurityError on localStorage/sessionStorage getters never throws into React render
    Object.defineProperty(globalThis, "localStorage", {
      configurable: true,
      get() {
        throw new DOMException("SecurityError", "SecurityError");
      },
    });
    Object.defineProperty(globalThis, "sessionStorage", {
      configurable: true,
      get() {
        throw new DOMException("SecurityError", "SecurityError");
      },
    });
    assert.doesNotThrow(() => loadKnowledgeNotes());
    assert.doesNotThrow(() => saveKnowledgeNotes([existingDraft]));
    assert.doesNotThrow(() => loadPendingNoteEdits());
    assert.doesNotThrow(() => storePendingNoteEdits(tab1Pending));
  } finally {
    if (prevLocal) Object.defineProperty(globalThis, "localStorage", prevLocal);
    else delete globalThis.localStorage;
    if (prevSession) Object.defineProperty(globalThis, "sessionStorage", prevSession);
    else delete globalThis.sessionStorage;
  }
});

void test("large 266KB+ note fingerprinting, deep search, 600-line diff, dark surface default, 413 error event, and bfcache reconnect", async (t) => {
  // 1. Default surface theme respects dark/light auto mode when unset
  assert.equal(loadNotesSurfaceTheme(), "auto");

  // 2. Exact FNV-1a fingerprint determinism with in-place mutation and transient layout ignoring on 266KB widget
  const bigWidget = {
    id: "w_266k",
    type: "widget",
    props: { componentId: "bug-ledger", propsJson: JSON.stringify({ issues: "I".repeat(270_000) }), heightPx: 500, collapsed: false },
  };
  const para = { id: "p_tail", type: "paragraph", content: [{ type: "text", text: `${"prefix ".repeat(40)  }deepTargetToken`, styles: {} }] };
  const fp1 = computeNoteContentFingerprint("Big Note", [bigWidget, para]);
  const fpResized = computeNoteContentFingerprint("Big Note", [
    { ...bigWidget, props: { ...bigWidget.props, heightPx: 780, collapsed: true, sideMapOpen: true } },
    para,
  ]);
  assert.equal(unk(fp1), fpResized);

  // In-place prop mutation on the same block reference must still invalidate fingerprint cache
  const mutableBlock = { id: "m1", type: "math", props: { latex: "x^2" } };
  const fpBeforeMut = computeNoteContentFingerprint("Mut", [mutableBlock]);
  mutableBlock.props.latex = "x^3";
  const fpAfterMut = computeNoteContentFingerprint("Mut", [mutableBlock]);
  assert.notEqual(fpBeforeMut, fpAfterMut);

  // 3. searchNotesRanked finds tokens past 180 chars and centers the match snippet (and ignores empty paragraphs for "正文")
  const [noteBig] = createKnowledgeNote([], {
    id: "n_deep",
    title: "Deep Search Note",
    blocks: [bigWidget, para, { id: "p_empty", type: "paragraph", content: [] }],
  }).notes;
  const deepHits = searchNotesRanked([noteBig], "deeptargettoken");
  assert.equal(deepHits.length, 1);
  assert.equal(deepHits[0].matchedBlockId, "p_tail");
  assert.ok(deepHits[0].snippet?.includes("deepTargetToken"));
  assert.equal(searchNotesRanked([{ ...noteBig, title: "Empty", blocks: [{ id: "e1", type: "paragraph", content: [] }] }], "正文").length, 0);

  // 4. computeLineDiff trims 600-line prefix/suffix so a 1-line insertion produces 1 add row instead of 300 false diffs
  const base600 = Array.from({ length: 600 }, (_, i) => `Line ${i}`).join("\n");
  const inserted601 = [
    ...Array.from({ length: 300 }, (_, i) => `Line ${i}`),
    "Inserted middle line",
    ...Array.from({ length: 300 }, (_, i) => `Line ${300 + i}`),
  ].join("\n");
  const rows = computeLineDiff(base600, inserted601);
  assert.equal(rows.filter((r) => r.kind === "add").length, 1);
  assert.equal(rows.filter((r) => r.kind === "del").length, 0);

  // 5. HTTP 413 on syncRemoteKnowledgeNotes surfaces fatal error & dispatches NOTES_SYNC_ERROR_EVENT
  /** @type {Array<Record<string, unknown>>} */
  const capturedSyncErrs = [];
  /** @param {Event} ev */
  const onSyncErr = (ev) => {
    assert.ok(ev instanceof CustomEvent);
    capturedSyncErrs.push(asObj(ev.detail));
  };
  window.addEventListener(NOTES_SYNC_ERROR_EVENT, onSyncErr);
  t.mock.method(globalThis, "fetch", () =>
    Promise.resolve(
      new Response(JSON.stringify({ error: "Payload too large (>10MB)" }), {
        status: 413,
        headers: { "content-type": "application/json" },
      }),
    ),
  );
  try {
    const res = await syncRemoteKnowledgeNotes({ folders: [], notes: [noteBig] });
    assert.equal(res.status, "unavailable");
    assert.equal(res.fatal, true);
    assert.equal(res.statusCode, 413);
    assert.ok(res.error?.includes("10 MB"));
    assert.equal(capturedSyncErrs.at(-1)?.statusCode, 413);
  } finally {
    window.removeEventListener(NOTES_SYNC_ERROR_EVENT, onSyncErr);
  }

  // 6. widgetStore bfcache pagehide clears stale SSE state cleanly without throwing
  const hideEv = new Event("pagehide");
  Object.defineProperty(hideEv, "persisted", { value: true });
  window.dispatchEvent(hideEv);
  assert.equal(getComponentsSnapshot().sseConnected, false);
});
