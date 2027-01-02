import type { NoteBlockLike } from "./notesStore";

export interface BlockHierarchyInfo {
  depth: number;
  index: number;
  siblingCount: number;
  parentId: string | null;
  prevSiblingId: string | null;
  canIndent: boolean;
  canOutdent: boolean;
  canMoveUp: boolean;
  canMoveDown: boolean;
}

function cloneRecord(value: Record<string, unknown>): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(value)) {
    out[k] = cloneInlineValue(v);
  }
  return out;
}

function cloneInlineValue(value: unknown): unknown {
  if (value === null || typeof value !== "object") return value;
  if (Array.isArray(value)) return value.map(cloneInlineValue);
  const out: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(value)) {
    out[k] = cloneInlineValue(v);
  }
  return out;
}

function cloneBlockShallow(b: NoteBlockLike, children?: NoteBlockLike[]): NoteBlockLike {
  return {
    ...b,
    props: b.props ? cloneRecord(b.props) : undefined,
    ...(b.content !== undefined ? { content: cloneInlineValue(b.content) } : {}),
    children: children ?? (Array.isArray(b.children) ? [...b.children] : []),
  };
}

function isNoteBlockLike(value: unknown): value is NoteBlockLike {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function isEmptyPlaceholderParagraph(block: NoteBlockLike | null | undefined): boolean {
  if (block?.type !== "paragraph") return false;
  if (Array.isArray(block.children) && block.children.length > 0) return false;
  if (block.content === undefined || block.content === "") return true;
  if (!Array.isArray(block.content)) return false;
  if (block.content.length === 0) return true;
  return block.content.every((item: unknown) => {
    if (!item || typeof item !== "object") return false;
    const typeVal = "type" in item ? item.type : undefined;
    const textVal = "text" in item ? item.text : undefined;
    return typeVal === "text" && typeof textVal === "string" && textVal === "";
  });
}

function isToggleContainerBlock(block: NoteBlockLike): boolean {
  return block.type === "toggleListItem" || (block.type === "heading" && Boolean(block.props?.isToggleable));
}

function escapeCssAttr(value: string): string {
  if (typeof CSS !== "undefined" && typeof CSS.escape === "function") {
    return CSS.escape(value);
  }
  return value.replace(/["\\]/g, "\\$&");
}

/**
 * Inspects a block's exact nesting depth and available hierarchy moves (`Indent`, `Outdent`, `Up`, `Down`)
 * inside a BlockNote document tree — works deterministically even for `content: "none"` custom blocks!
 */
export function getBlockHierarchyInfo(
  blocks: readonly NoteBlockLike[],
  blockId: string,
): BlockHierarchyInfo | null {
  const visit = (
    list: readonly NoteBlockLike[],
    depth: number,
    parentId: string | null,
  ): BlockHierarchyInfo | null => {
    for (let i = 0; i < list.length; i++) {
      const cur = list[i];
      if (cur.id === blockId) {
        return {
          depth,
          index: i,
          siblingCount: list.length,
          parentId,
          prevSiblingId: i > 0 ? (list[i - 1].id ?? null) : null,
          canIndent: i > 0,
          canOutdent: depth > 0 && parentId !== null,
          canMoveUp: i > 0,
          canMoveDown: i < list.length - 1,
        };
      }
      if (Array.isArray(cur.children) && cur.children.length > 0) {
        const hit = visit(cur.children, depth + 1, cur.id ?? null);
        if (hit) return hit;
      }
    }
    return null;
  };
  return visit(blocks, 0, null);
}

/** Moves `blockId` into the end of its immediately preceding sibling's `children` (auto-expanding collapsed toggles/cards). */
export function indentBlockInTree(
  blocks: readonly NoteBlockLike[],
  blockId: string,
): { blocks: NoteBlockLike[]; changed: boolean; newParentId: string | null } {
  if (!blockId) return { blocks: [...blocks], changed: false, newParentId: null };

  const rewrite = (
    list: readonly NoteBlockLike[],
  ): { blocks: NoteBlockLike[]; changed: boolean; newParentId: string | null } => {
    const idx = list.findIndex((b) => b.id === blockId);
    if (idx > 0) {
      const out = [...list];
      const moving = cloneBlockShallow(out[idx]);
      out.splice(idx, 1);
      const prev = out[idx - 1];
      const newParentId = prev.id ?? null;
      const nextProps = prev.props ? cloneRecord(prev.props) : undefined;
      if (nextProps && "collapsed" in nextProps && nextProps.collapsed === true) {
        nextProps.collapsed = false;
      }
      const prevChildren = Array.isArray(prev.children) ? prev.children : [];
      const replacePlaceholder =
        isToggleContainerBlock(prev) &&
        prevChildren.length === 1 &&
        isEmptyPlaceholderParagraph(prevChildren[0]) &&
        !isEmptyPlaceholderParagraph(moving);
      out[idx - 1] = {
        ...prev,
        props: nextProps,
        children: replacePlaceholder ? [moving] : [...prevChildren, moving],
      };
      return { blocks: out, changed: true, newParentId };
    }
    if (idx === 0) return { blocks: [...list], changed: false, newParentId: null };

    let didChange = false;
    let foundParentId: string | null = null;
    const out: NoteBlockLike[] = [];
    for (const b of list) {
      if (didChange || !Array.isArray(b.children) || b.children.length === 0) {
        out.push(b);
        continue;
      }
      const sub = rewrite(b.children);
      if (!sub.changed) {
        out.push(b);
        continue;
      }
      didChange = true;
      foundParentId = sub.newParentId;
      out.push(cloneBlockShallow(b, sub.blocks));
    }
    return {
      blocks: didChange ? out : [...list],
      changed: didChange,
      newParentId: foundParentId,
    };
  };

  return rewrite(blocks);
}

/** Lifts `blockId` out of its parent's `children` and inserts it immediately after its parent at `depth - 1`. */
export function outdentBlockInTree(
  blocks: readonly NoteBlockLike[],
  blockId: string,
): { blocks: NoteBlockLike[]; changed: boolean } {
  if (!blockId) return { blocks: [...blocks], changed: false };

  const rewrite = (list: readonly NoteBlockLike[]): { blocks: NoteBlockLike[]; changed: boolean } => {
    let didChange = false;
    const out: NoteBlockLike[] = [];
    for (const item of list) {
      if (didChange) {
        out.push(item);
        continue;
      }
      const children = Array.isArray(item.children) ? item.children : [];
      const childIdx = children.findIndex((c) => c.id === blockId);
      if (childIdx !== -1) {
        didChange = true;
        const remainingChildren = children.slice(0, childIdx);
        const lifted = cloneBlockShallow(children[childIdx]);
        // Any trailing siblings after `lifted` become children of `lifted` (standard Notion/outliner behavior)
        const trailing = children.slice(childIdx + 1);
        const liftedWithTrailing: NoteBlockLike =
          trailing.length > 0
            ? { ...lifted, children: [...(lifted.children ?? []), ...trailing] }
            : lifted;
        out.push(cloneBlockShallow(item, remainingChildren), liftedWithTrailing);
      } else if (children.length > 0) {
        const sub = rewrite(children);
        if (sub.changed) {
          didChange = true;
          out.push(cloneBlockShallow(item, sub.blocks));
        } else {
          out.push(item);
        }
      } else {
        out.push(item);
      }
    }
    return { blocks: didChange ? out : [...list], changed: didChange };
  };

  return rewrite(blocks);
}

/** Swaps `blockId` up or down among its siblings at the current nesting level. */
export function moveBlockInTree(
  blocks: readonly NoteBlockLike[],
  blockId: string,
  direction: "up" | "down",
): { blocks: NoteBlockLike[]; changed: boolean } {
  if (!blockId) return { blocks: [...blocks], changed: false };

  const rewrite = (list: readonly NoteBlockLike[]): { blocks: NoteBlockLike[]; changed: boolean } => {
    const idx = list.findIndex((b) => b.id === blockId);
    if (idx !== -1) {
      const targetIdx = direction === "up" ? idx - 1 : idx + 1;
      if (targetIdx >= 0 && targetIdx < list.length) {
        const out = [...list];
        const tmp = out[idx];
        out[idx] = out[targetIdx];
        out[targetIdx] = tmp;
        return { blocks: out, changed: true };
      }
      return { blocks: [...list], changed: false };
    }
    let didChange = false;
    const out: NoteBlockLike[] = [];
    for (const b of list) {
      if (didChange || !Array.isArray(b.children) || b.children.length === 0) {
        out.push(b);
        continue;
      }
      const sub = rewrite(b.children);
      if (!sub.changed) {
        out.push(b);
        continue;
      }
      didChange = true;
      out.push(cloneBlockShallow(b, sub.blocks));
    }
    return { blocks: didChange ? out : [...list], changed: didChange };
  };

  return rewrite(blocks);
}

export interface MinimalBlockTreeEditor {
  document: unknown[];
  replaceBlocks(toRemove: unknown[], replacements: NoteBlockLike[]): unknown;
}

export function applyBlockHierarchyAction(
  editor: MinimalBlockTreeEditor,
  blockId: string,
  action: "indent" | "outdent" | "up" | "down",
): boolean {
  const current = editor.document.filter(isNoteBlockLike);
  const res =
    action === "indent"
      ? indentBlockInTree(current, blockId)
      : action === "outdent"
        ? outdentBlockInTree(current, blockId)
        : moveBlockInTree(current, blockId, action);
  if (!res.changed) return false;
  editor.replaceBlocks(editor.document, res.blocks);
  // If indenting under a closed BlockNote toggle (`data-show-children="false"`), auto-expand it so the block stays visible!
  if (
    action === "indent" &&
    "newParentId" in res &&
    typeof res.newParentId === "string" &&
    typeof document !== "undefined" &&
    typeof window !== "undefined" &&
    typeof window.requestAnimationFrame === "function"
  ) {
    const parentId = res.newParentId;
    window.requestAnimationFrame(() => {
      const parentOuter = document.querySelector<HTMLElement>(
        `.orx-notes-editor [data-id="${escapeCssAttr(parentId)}"]`,
      );
      const closedToggle = parentOuter?.querySelector<HTMLElement>(
        '[data-show-children="false"] > .bn-toggle-button, .bn-toggle-button[aria-expanded="false"]',
      );
      closedToggle?.click();
    });
  }
  return true;
}
