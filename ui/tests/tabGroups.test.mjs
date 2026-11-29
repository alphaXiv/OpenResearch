import assert from "node:assert/strict";
import { test } from "node:test";
import {
  assignTabToGroup,
  createTabGroup,
  findTabGroup,
  recolorTabGroup,
  removeTabFromGroup,
  renameTabGroup,
  replaceTabKeyInGroups,
  toggleTabGroupCollapsed,
  ungroupTabGroup,
} from "../src/tabGroups.ts";

test("createTabGroup creates a colored group and moves initial tab out of prior groups", () => {
  const first = createTabGroup([], { id: "g1", name: "Baseline", color: "blue", tabKey: "side:s1" });
  assert.equal(first.groups.length, 1);
  assert.deepEqual(first.created.tabKeys, ["side:s1"]);

  const second = createTabGroup(first.groups, { id: "g2", name: "Ablation", color: "green", tabKey: "side:s1" });
  assert.equal(second.groups.length, 2);
  assert.deepEqual(second.groups[0].tabKeys, []);
  assert.deepEqual(second.groups[1].tabKeys, ["side:s1"]);
  assert.equal(findTabGroup(second.groups, "side:s1")?.id, "g2");
});

test("assignTabToGroup moves tab between groups and expands target group", () => {
  let groups = createTabGroup([], { id: "g1", name: "Prep", color: "blue", tabKey: "side:s1" }).groups;
  groups = createTabGroup(groups, { id: "g2", name: "Train", color: "amber" }).groups;
  groups = toggleTabGroupCollapsed(groups, "g2");
  assert.equal(groups[1].collapsed, true);

  groups = assignTabToGroup(groups, "side:s1", "g2");
  assert.deepEqual(groups[0].tabKeys, []);
  assert.deepEqual(groups[1].tabKeys, ["side:s1"]);
  assert.equal(groups[1].collapsed, false);

  groups = removeTabFromGroup(groups, "side:s1");
  assert.equal(findTabGroup(groups, "side:s1"), undefined);
});

test("rename, recolor, and ungroup behave cleanly", () => {
  let groups = createTabGroup([], { id: "g1", name: "Draft", color: "gray", tabKey: "side:s1" }).groups;
  groups = renameTabGroup(groups, "g1", "  Paper Writing  ");
  groups = recolorTabGroup(groups, "g1", "purple");
  assert.equal(groups[0].name, "Paper Writing");
  assert.equal(groups[0].color, "purple");

  groups = ungroupTabGroup(groups, "g1");
  assert.equal(groups.length, 0);
});

test("replaceTabKeyInGroups migrates draft key to real session id without duplicates", () => {
  let groups = createTabGroup([], { id: "g1", name: "Debug", color: "blue", tabKey: "__draft__" }).groups;
  groups = replaceTabKeyInGroups(groups, "__draft__", "s_real_123");
  assert.deepEqual(groups[0].tabKeys, ["s_real_123"]);
});
