import { matchesKeyboardEvent } from "@tanstack/react-hotkeys";
import { m } from "../paraglide/messages.js";
import { ltr } from "../i18n";

import { ChevronDown, ChevronRight } from "lucide-react";
import { FileTypeIcon } from "./FileTypeIcon";
import {
  FileRenameInput,
  type FileContextMenuEvent,
} from "./FileTreeActions";
import { tabOpenGestureHandlers, type TabOpenIntent } from "../tabPreview";

export const FILE_TREE_ROW_CLASS_NAME = [
  "file-tree-row flex min-w-0 items-center gap-2 w-full py-1.5 ps-2.5 pe-1.75 mac-titlebar:pe-2.25 rounded-md border-0",
  "bg-transparent text-text text-start cursor-pointer font-[inherit]",
  "[&:hover]:bg-surface [&_>_svg]:shrink-0",
  "[&_>_svg]:text-subtext [&_>_svg.file-tree-chevron]:text-muted",
].join(" ");

const FILE_TREE_CHEVRON_CLASS_NAME = [
  "file-tree-chevron text-muted shrink-0 [button&]:inline-flex",
  "[button&]:items-center [button&]:justify-center [button&]:size-3.5",
  "[button&]:p-0 [button&]:border-0 [button&]:bg-transparent",
  "[button&_>_svg]:transition-transform [button&_>_svg]:duration-120 [button&_>_svg]:ease-standard [button&_>_svg.open]:rotate-90",
].join(" ");

export interface DirNode {
  dirs: Map<string, DirNode>;
  files: string[];
}

function emptyDir(): DirNode {
  return { dirs: new Map(), files: [] };
}

export function buildTree(entries: string[]): DirNode {
  const root = emptyDir();
  for (const path of entries) {
    const parts = path.split("/");
    let node = root;
    for (let i = 0; i < parts.length - 1; i++) {
      const name = parts[i];
      let next = node.dirs.get(name);
      if (!next) {
        next = emptyDir();
        node.dirs.set(name, next);
      }
      node = next;
    }
    node.files.push(parts[parts.length - 1]);
  }
  return root;
}

function DirRow({
  name,
  node,
  path,
  depth,
  toggled,
  onToggle,
  onOpenFile,
  renamingPath,
  onContextMenu,
  onRename,
  onCancelRename,
}: {
  name: string;
  node: DirNode;
  path: string;
  depth: number;
  toggled: ReadonlySet<string>;
  onToggle: (path: string) => void;
  onOpenFile: (path: string, intent: TabOpenIntent) => void;
  renamingPath?: string | null;
  onContextMenu?: (event: FileContextMenuEvent, path: string) => void;
  onRename?: (path: string, name: string) => void;
  onCancelRename?: () => void;
}) {
  const defaultOpen = depth === 0;
  const isOpen = toggled.has(path) ? !defaultOpen : defaultOpen;
  return (
    <>
      <button
        type="button"
        data-keyboard-item
        data-keyboard-path={path}
        aria-expanded={isOpen}
        className={FILE_TREE_ROW_CLASS_NAME}
        style={{ paddingInlineStart: 8 + depth * 14 }}
        onClick={() => onToggle(path)}
        title={path}
      >
        {isOpen ? (
          <ChevronDown size={14} className={FILE_TREE_CHEVRON_CLASS_NAME} />
        ) : (
          <ChevronRight size={14} className={FILE_TREE_CHEVRON_CLASS_NAME} />
        )}
        <span className="file-tree-name flex-1 min-w-0 overflow-hidden text-ellipsis whitespace-nowrap">{name}</span>
      </button>
      {isOpen && (
        <TreeLevel
          node={node}
          parentPath={path}
          depth={depth + 1}
          toggled={toggled}
          onToggle={onToggle}
          onOpenFile={onOpenFile}
          renamingPath={renamingPath}
          onContextMenu={onContextMenu}
          onRename={onRename}
          onCancelRename={onCancelRename}
       />
      )}
    </>
  );
}

export function TreeLevel({
  node,
  parentPath,
  depth,
  toggled,
  onToggle,
  onOpenFile,
  renamingPath,
  onContextMenu,
  onRename,
  onCancelRename,
}: {
  node: DirNode;
  parentPath: string;
  depth: number;
  toggled: ReadonlySet<string>;
  onToggle: (path: string) => void;
  onOpenFile: (path: string, intent: TabOpenIntent) => void;
  renamingPath?: string | null;
  onContextMenu?: (event: FileContextMenuEvent, path: string) => void;
  onRename?: (path: string, name: string) => void;
  onCancelRename?: () => void;
}) {
  const dirNames = [...node.dirs.keys()].sort((a, b) => a.localeCompare(b));
  const fileNames = [...node.files].sort((a, b) => a.localeCompare(b));
  return (
    <>
      {dirNames.map((name) => {
        const path = parentPath ? `${parentPath}/${name}` : name;
        return (
          <DirRow
            key={`d:${path}`}
            name={name}
            node={node.dirs.get(name)!}
            path={path}
            depth={depth}
            toggled={toggled}
            onToggle={onToggle}
            onOpenFile={onOpenFile}
            renamingPath={renamingPath}
            onContextMenu={onContextMenu}
            onRename={onRename}
            onCancelRename={onCancelRename}
         />
        );
      })}
      {fileNames.map((name) => {
        const path = parentPath ? `${parentPath}/${name}` : name;
        if (renamingPath === path && onRename && onCancelRename) {
          return (
            <div
              key={`f:${path}`}
              className={FILE_TREE_ROW_CLASS_NAME}
              style={{ paddingInlineStart: 8 + depth * 14 }}
            >
              <FileTypeIcon name={name} />
              <FileRenameInput
                name={name}
                onCommit={(next) => onRename(path, next)}
                onCancel={onCancelRename}
             />
            </div>
          );
        }
        const openHandlers = tabOpenGestureHandlers<HTMLButtonElement>((intent) =>
          onOpenFile(path, intent),
        );
        return (
          <button
            key={`f:${path}`}
            type="button"
            data-keyboard-item
            data-keyboard-path={path}
            className={FILE_TREE_ROW_CLASS_NAME}
            style={{ paddingInlineStart: 8 + depth * 14 }}
            {...openHandlers}
            onContextMenu={(event) => {
              if (!onContextMenu) return;
              event.preventDefault();
              onContextMenu(event, path);
            }}
            onKeyDown={(event) => {
              if (onContextMenu && (event.key === "ContextMenu" || matchesKeyboardEvent(event.nativeEvent, "Shift+F10"))) {
                event.preventDefault();
                onContextMenu(event, path);
                return;
              }
              openHandlers.onKeyDown(event);
            }}
            title={m.a11y_keep_open({ name: ltr(path) })}
          >
            <FileTypeIcon name={name} />
            <span className="file-tree-name flex-1 min-w-0 overflow-hidden text-ellipsis whitespace-nowrap">{name}</span>
          </button>
        );
      })}
    </>
  );
}
