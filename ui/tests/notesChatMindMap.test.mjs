import { test } from "node:test";
import assert from "node:assert/strict";
import { act, createElement } from "react";
import { render, press, serveApp, settle } from "./render.mjs";
import { buildSideChatTree } from "../src/notes/plugins/chat/chatEmbedHelpers.ts";
import {
  NotesChatMindMap,
  buildMindMapGraphLayout,
  collectEmptyBranchIds,
  computeDescendantCounts,
  findActiveLineageIds,
} from "../src/notes/plugins/chat/NotesChatMindMap.tsx";

const noop = () => {};

/** @param {unknown} v */
const unk = (v) => v;

/** @param {Element | null | undefined} el */
async function clickEl(el) {
  assert.ok(el instanceof HTMLElement);
  await act(async () => {
    el.click();
    await Promise.resolve();
  });
}

/**
 * @param {string} id
 * @param {string | null} [parent]
 * @param {{ title?: string; createdAt?: number; updatedAt?: number; busy?: boolean }} [extra]
 */
function makeSession(id, parent = null, extra = {}) {
  return {
    id,
    projectId: "proj-1",
    harness: "codex",
    title: extra.title ?? id,
    sideParentSessionId: parent,
    createdAt: extra.createdAt ?? 100,
    updatedAt: extra.updatedAt ?? 100,
    busy: Boolean(extra.busy),
    archived: false,
    ...extra,
  };
}

void test("buildMindMapGraphLayout builds 2D bezier and 360° radial star-map layouts with active lineage edges", () => {
  const sessions = [
    makeSession("b1", "root", { title: "北向假设", createdAt: 10 }),
    makeSession("b2", "root", { title: "东向实验", createdAt: 20 }),
    makeSession("b3", "root", { title: "南向对照", createdAt: 30 }),
    makeSession("b4", "root", { title: "西向消融", createdAt: 40 }),
    makeSession("b2_1", "b2", { title: "子实验 A", createdAt: 50 }),
  ];
  const tree = buildSideChatTree(sessions, "root");
  const { byId: descendantCounts, rootTotal } = computeDescendantCounts(tree.roots);
  assert.equal(rootTotal, 5);
  assert.equal(descendantCounts.get("b2"), 1);
  assert.equal(descendantCounts.get("b1"), 0);

  const { ids: lineage, selectedTitle } = findActiveLineageIds(tree.roots, "root", "b2_1");
  assert.equal(selectedTitle, "子实验 A");
  assert.deepEqual(unk([...lineage].sort()), ["b2", "b2_1", "root"]);

  const baseOpts = {
    rootSessionId: "root",
    rootTitle: "主对话",
    rootBusy: false,
    treeRoots: tree.roots,
    selectedSideId: "b2_1",
    collapsedIds: new Set(),
    expandedIds: new Set(),
    descendantCounts,
    rootDescendantTotal: rootTotal,
    activeLineageIds: lineage,
    editable: true,
    onToggleExpand: noop,
    onToggleCollapse: noop,
    onOpenTranscript: noop,
    onForkChild: noop,
    onOpenExternal: noop,
  };

  // 2D left-to-right mindmap
  const ltr = buildMindMapGraphLayout({ ...baseOpts, style: "mindmap" });
  assert.equal(ltr.nodes.length, 6);
  assert.equal(ltr.edges.length, 5);
  const rootLtr = ltr.nodes.find((n) => n.id === "root");
  const childLtr = ltr.nodes.find((n) => n.id === "b2");
  const grandLtr = ltr.nodes.find((n) => n.id === "b2_1");
  assert.ok(rootLtr.position.x < childLtr.position.x);
  assert.ok(childLtr.position.x < grandLtr.position.x);
  assert.equal(grandLtr.data.selected, true);
  assert.equal(childLtr.data.inActiveLineage, true);

  const activeEdge1 = ltr.edges.find((e) => e.id === "e-root-b2");
  const activeEdge2 = ltr.edges.find((e) => e.id === "e-b2-b2_1");
  const inactiveEdge = ltr.edges.find((e) => e.id === "e-root-b1");
  assert.equal(activeEdge1.style.stroke, "var(--accent-blue)");
  assert.equal(activeEdge2.style.stroke, "var(--accent-blue)");
  assert.notEqual(inactiveEdge.style.stroke, "var(--accent-blue)");

  // 360° radial star-map distributes branches across both left and right hemispheres around root
  const radial = buildMindMapGraphLayout({ ...baseOpts, style: "radial" });
  assert.equal(radial.nodes.length, 6);
  const rootRad = radial.nodes.find((n) => n.id === "root");
  const branchXs = ["b1", "b2", "b3", "b4"].map(
    (id) => radial.nodes.find((n) => n.id === id).position.x - rootRad.position.x,
  );
  const branchYs = ["b1", "b2", "b3", "b4"].map(
    (id) => radial.nodes.find((n) => n.id === id).position.y - rootRad.position.y,
  );
  assert.ok(branchXs.some((dx) => dx > 100), "has branch in right hemisphere");
  assert.ok(branchXs.some((dx) => dx < -100), "has branch in left hemisphere");
  assert.ok(branchYs.some((dy) => dy < -100), "has branch in upper hemisphere");
  assert.ok(branchYs.some((dy) => dy > 100), "has branch in lower hemisphere");

  // Left-hemisphere edges exit src-left -> tgt-right; right-hemisphere edges exit src-right -> tgt-left
  const leftBranchEdge = radial.edges.find((e) => e.target === "b4");
  const rightBranchEdge = radial.edges.find((e) => e.target === "b2");
  assert.equal(leftBranchEdge.sourceHandle, "src-left");
  assert.equal(leftBranchEdge.targetHandle, "tgt-right");
  assert.equal(rightBranchEdge.sourceHandle, "src-right");
  assert.equal(rightBranchEdge.targetHandle, "tgt-left");

  // Folding b2 hides only b2_1 while keeping b2 visible with descendantCount = 1
  const folded = buildMindMapGraphLayout({
    ...baseOpts,
    style: "mindmap",
    collapsedIds: new Set(["b2"]),
  });
  assert.equal(folded.nodes.some((n) => n.id === "b2"), true);
  assert.equal(folded.nodes.some((n) => n.id === "b2_1"), false);
  assert.equal(folded.nodes.find((n) => n.id === "b2").data.descendantCount, 1);
});

void test("NotesChatMindMap renders single empty state, active branch pill, tooltips, mode switch, Escape, and unfolds parent on fork", async () => {
  localStorage.removeItem("openresearch-notes-branch-style");
  serveApp();

  // 1. Empty state renders once (never duplicate empty-state placeholders)
  const emptyView = await render(
    createElement(NotesChatMindMap, {
      rootSessionId: "root",
      rootTitle: "超长主对话标题用于测试截断提示",
      rootBusy: false,
      treeRoots: [],
      totalCount: 0,
      selectedSideId: null,
      heightPx: 420,
      editable: true,
      creatingBranch: false,
      onSelectSide: noop,
      onCreateBranch: () => Promise.resolve(),
      onClose: noop,
      onOpenSession: noop,
    }),
  );
  await settle();
  const emptyMatches = [...emptyView.container.querySelectorAll("div")].filter((el) =>
    el.textContent.includes("暂无子分支"),
  );
  assert.ok(emptyMatches.length >= 1);
  assert.equal(emptyView.container.textContent.includes("还没有分支。点右上角"), false);
  await emptyView.unmount();

  // 2. Populated tree: active branch pill, truncation tooltips, collapse + auto-unfold on fork, and Escape
  const sessions = [
    makeSession("c1", "root", { title: "第一分支：收敛速率详细对比分析", createdAt: 10 }),
    makeSession("c1_1", "c1", { title: "子分支：学习率退火实验", createdAt: 20 }),
  ];
  const tree = buildSideChatTree(sessions, "root");
  let selectedId = "c1";
  let closedCount = 0;
  /** @type {string[]} */
  const forkedParents = [];

  const renderMap = () =>
    createElement(NotesChatMindMap, {
      rootSessionId: "root",
      rootTitle: "主线任务",
      rootBusy: true,
      treeRoots: tree.roots,
      totalCount: tree.totalCount,
      selectedSideId: selectedId,
      heightPx: 420,
      editable: true,
      creatingBranch: false,
      branchStatusText: "当前 Agent 停止较慢（>5s），正在等待本轮收尾后再创建分支…",
      onSelectSide: (next) => {
        selectedId = next;
      },
      onCreateBranch: (parentId) => {
        forkedParents.push(parentId);
        return Promise.resolve();
      },
      onClose: () => {
        closedCount += 1;
      },
      onOpenSession: noop,
    });

  const view = await render(renderMap());
  await settle();

  // Active branch pill + live branch status banner + full title truncation tooltip
  const activePill = view.container.querySelector("[data-active-branch-pill]");
  assert.ok(activePill);
  assert.match(activePill.getAttribute("title"), /第一分支：收敛速率详细对比分析/);

  const statusBanner = view.container.querySelector('[role="status"][data-branch-status]');
  assert.ok(statusBanner);
  assert.match(statusBanner.textContent, /停止较慢/);

  const c1Button = [...view.container.querySelectorAll("button")].find(
    (btn) => btn.textContent === "第一分支：收敛速率详细对比分析",
  );
  assert.ok(c1Button);
  assert.equal(c1Button.getAttribute("title"), "第一分支：收敛速率详细对比分析");
  assert.equal(c1Button.getAttribute("aria-current"), "true");

  // Collapse c1 -> hides c1_1 and shows +1 badge; then creating a child branch off c1 auto-unfolds c1!
  const foldBtn = view.container.querySelector('[data-branch-fold="c1"]');
  assert.ok(foldBtn);
  assert.equal(foldBtn.getAttribute("aria-expanded"), "true");
  await clickEl(foldBtn);
  assert.equal(foldBtn.getAttribute("aria-expanded"), "false");
  assert.equal(
    [...view.container.querySelectorAll("button")].some((b) => b.textContent === "子分支：学习率退火实验"),
    false,
  );

  const forkFromC1Btn = view.container.querySelector('button[aria-label="从 第一分支：收敛速率详细对比分析 创建子分支"]');
  assert.ok(forkFromC1Btn);
  await clickEl(forkFromC1Btn);
  assert.deepEqual(unk(forkedParents), ["c1"]);
  assert.equal(foldBtn.getAttribute("aria-expanded"), "true");
  assert.equal(
    [...view.container.querySelectorAll("button")].some((b) => b.textContent === "子分支：学习率退火实验"),
    true,
  );

  // Switch mode to 360° radial star-map -> exposes zoom controls
  const radialModeBtn = view.container.querySelector('button[data-mindmap-mode="radial"]');
  assert.ok(radialModeBtn);
  await clickEl(radialModeBtn);
  assert.equal(radialModeBtn.getAttribute("aria-pressed"), "true");
  assert.ok(view.container.querySelector('button[aria-label="缩小导图视野"]'));
  assert.ok(view.container.querySelector('button[aria-label="放大导图视野"]'));
  assert.ok(view.container.querySelector('button[aria-label="自适应导图视野"]'));

  // Escape first clears active branch selection; second Escape closes the mindmap
  const rootEl = view.container.querySelector("[data-chat-mindmap-root]");
  await press("Escape", rootEl);
  assert.equal(selectedId, null);

  await view.rerender(renderMap());
  await press("Escape", rootEl);
  assert.equal(closedCount, 1);
});


void test("NotesChatMindMap shows visible 列表/导图/星图 labels, onboarding text, and collapses empty branches in narrow views", async () => {
  localStorage.removeItem("openresearch-notes-branch-style");
  serveApp();

  const sessions = [
    makeSession("active_b", "root", { title: "真实收敛消融分析", createdAt: 10 }),
    makeSession("empty_b1", "root", { title: "", createdAt: 20 }),
    makeSession("empty_b2", "root", { title: "新分支", createdAt: 30 }),
  ];
  const tree = buildSideChatTree(sessions, "root");
  const emptyIds = collectEmptyBranchIds(tree.roots, null);
  assert.deepEqual(unk([...emptyIds].sort()), ["empty_b1", "empty_b2"]);

  // Selected empty branch stays visible (never auto-hidden while user is viewing it)
  const emptyIdsWithSel = collectEmptyBranchIds(tree.roots, "empty_b1");
  assert.deepEqual(unk([...emptyIdsWithSel]), ["empty_b2"]);

  // buildMindMapGraphLayout excludes hiddenNodeIds cleanly and uses compact spacing
  const { byId: descendantCounts, rootTotal } = computeDescendantCounts(tree.roots);
  const compactGraph = buildMindMapGraphLayout({
    style: "mindmap",
    rootSessionId: "root",
    rootTitle: "主对话",
    rootBusy: false,
    treeRoots: tree.roots,
    selectedSideId: null,
    collapsedIds: new Set(),
    expandedIds: new Set(),
    descendantCounts,
    rootDescendantTotal: rootTotal,
    activeLineageIds: new Set(),
    editable: true,
    compact: true,
    hiddenNodeIds: emptyIds,
    onToggleExpand: noop,
    onToggleCollapse: noop,
    onOpenTranscript: noop,
    onForkChild: noop,
    onOpenExternal: noop,
  });
  assert.deepEqual(unk(compactGraph.nodes.map((n) => n.id)), ["root", "active_b"]);
  assert.equal(compactGraph.edges.length, 1);
  assert.equal(compactGraph.nodes[1].data.compact, true);

  // Render in compact narrow mode: visible segmented labels + collapsed empty branches toggle
  const view = await render(
    createElement(NotesChatMindMap, {
      rootSessionId: "root",
      rootTitle: "主对话",
      rootBusy: false,
      treeRoots: tree.roots,
      totalCount: tree.totalCount,
      selectedSideId: null,
      heightPx: 400,
      editable: true,
      creatingBranch: false,
      compact: true,
      onSelectSide: noop,
      onCreateBranch: () => Promise.resolve(),
      onClose: noop,
      onOpenSession: noop,
    }),
  );
  await settle();

  const switcher = view.container.querySelector('[role="group"][aria-label="分支视图切换"]');
  assert.ok(switcher);
  assert.equal(view.container.querySelector('button[data-mindmap-mode="outline"]').textContent.trim(), "列表");
  assert.equal(view.container.querySelector('button[data-mindmap-mode="mindmap"]').textContent.trim(), "导图");
  assert.equal(view.container.querySelector('button[data-mindmap-mode="radial"]').textContent.trim(), "星图");

  // Empty branches collapsed by default in narrow view; real branch visible
  assert.equal(view.container.textContent.includes("真实收敛消融分析"), true);
  assert.equal(view.container.textContent.includes("新分支"), false);
  const toggleEmptyBtn = view.container.querySelector("[data-empty-branches-toggle]");
  assert.ok(toggleEmptyBtn);
  assert.match(toggleEmptyBtn.textContent, /已折叠 2 个空分支/);

  // Expanding reveals empty branches
  await clickEl(toggleEmptyBtn);
  assert.equal(view.container.textContent.includes("新分支"), true);
  assert.equal(toggleEmptyBtn.getAttribute("aria-expanded"), "true");
});
