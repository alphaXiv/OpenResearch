import { getLocale } from "./host";

const ZH = {
  appNotes: "笔记",
  allBugTags: "全部标签",
  filterBugs: "筛选 Bug",
  newBug: "新建 Bug",
  newNote: "新建笔记",
  newFolder: "新建文件夹",
  untitled: "未命名笔记",
  untitledFolder: "新建文件夹",
  copyMarkdown: "复制 Markdown",
  copyLink: "复制链接",
  plugins: "插件",
  pluginCenter: "插件中心",
  deleteNote: "删除笔记",
  deleteFolder: "删除文件夹",
  emptyHint: "选择或新建一篇笔记，使用 Notion 风格折叠块记录知识点。",
  expandSubpages: "展开子页面",
  collapseSubpages: "收起子页面",
  editNoteTitle: "编辑笔记标题",
  renameNote: "重命名笔记",
  renameNoteHint: "重命名 (F2)",
  newSubpage: "新建子页面",
  unstar: "取消星标",
  starPin: "星标置顶",
  confirmDeleteNote: "确认删除笔记",
  confirmDeleteFolder: "确认删除文件夹",
  confirm: "确认",
  collapseSidebar: "收起笔记侧栏",
  galleryClosedDuringImport: "收藏夹已关闭，请重新打开原笔记并再次添加素材。",
  galleryLockedDuringImport: "笔记已锁定，请解锁后再次添加素材。",
  resizeSidebar: "调整笔记侧栏宽度",
  resizeSidebarHint: "拖拽或使用左右方向键调节宽度 · 双击还原",
  newDatabase: "新建数据表",
  newDatabaseHint: "新建数据表（消融实验 / 文献 / Bug 看板）",
  searchNotes: "搜索笔记",
  searchNotesPlaceholder: "搜索笔记...",
  clearSearch: "清除搜索",
  openCommandPaletteHint: "打开全局命令面板与中文搜索",
  pinnedSection: "星标",
  documentsSection: "文档",
  expandFolder: "展开文件夹",
  collapseFolder: "收起文件夹",
  renameFolder: "重命名文件夹",
  editFolderName: "编辑文件夹名称",
  folderToggleRenameHint: "单击展开/收起，双击重命名",
  moveToRootDrop: "松开移至根目录",
  moveToRoot: "移至根目录",
  duplicateNote: "复制副本",
  newNoteHere: "在此新建笔记",
  noMatchingNotes: "没有匹配的笔记内容",
  emptyNotesHint: "暂无笔记，新建第一篇记录研究想法",
  trash: "回收站",
  emptyTrash: "清空",
  confirmEmptyTrash: "确认清空回收站",
  trashEmpty: "回收站为空",
  restoreNote: "还原笔记",
  purgeNote: "永久删除",
  notesTreeAria: "笔记目录树",
} as const;

const EN = {
  appNotes: "Notes",
  allBugTags: "All tags",
  filterBugs: "Filter bugs",
  newBug: "New bug",
  newNote: "New note",
  newFolder: "New folder",
  untitled: "Untitled note",
  untitledFolder: "Folder",
  copyMarkdown: "Copy Markdown",
  copyLink: "Copy link",
  plugins: "Plugins",
  pluginCenter: "Extensions",
  deleteNote: "Delete note",
  deleteFolder: "Delete folder",
  emptyHint: "Select or create a note to capture knowledge with Notion-style toggle blocks.",
  expandSubpages: "Expand subpages",
  collapseSubpages: "Collapse subpages",
  editNoteTitle: "Edit note title",
  renameNote: "Rename note",
  renameNoteHint: "Rename (F2)",
  newSubpage: "New subpage",
  unstar: "Unstar",
  starPin: "Star & pin",
  confirmDeleteNote: "Confirm delete note",
  confirmDeleteFolder: "Confirm delete folder",
  confirm: "Confirm",
  collapseSidebar: "Collapse notes sidebar",
  galleryClosedDuringImport: "The gallery closed. Reopen the original note and add the item again.",
  galleryLockedDuringImport: "The note is locked. Unlock it and add the item again.",
  resizeSidebar: "Resize notes sidebar",
  resizeSidebarHint: "Drag or use the arrow keys to resize · double-click to reset",
  newDatabase: "New database",
  newDatabaseHint: "New database (experiments / papers / bugs)",
  searchNotes: "Search notes",
  searchNotesPlaceholder: "Search notes...",
  clearSearch: "Clear search",
  openCommandPaletteHint: "Open command palette & search",
  pinnedSection: "Starred",
  documentsSection: "Documents",
  expandFolder: "Expand folder",
  collapseFolder: "Collapse folder",
  renameFolder: "Rename folder",
  editFolderName: "Edit folder name",
  folderToggleRenameHint: "Click to expand/collapse, double-click to rename",
  moveToRootDrop: "Drop to move to root",
  moveToRoot: "Move to root",
  duplicateNote: "Duplicate",
  newNoteHere: "New note here",
  noMatchingNotes: "No matching notes",
  emptyNotesHint: "No notes yet. Create your first note.",
  trash: "Trash",
  emptyTrash: "Empty",
  confirmEmptyTrash: "Confirm empty trash",
  trashEmpty: "Trash is empty",
  restoreNote: "Restore note",
  purgeNote: "Delete permanently",
  notesTreeAria: "Notes tree",
} as const;

/** "⌘K" on Apple platforms, "Ctrl K" elsewhere. */
export function formatShortcut(key: string, platform: string): string {
  return /mac|iphone|ipad|ipod/i.test(platform) ? `⌘${key}` : `Ctrl ${key}`;
}

/** Platform-aware shortcut hint: "⌘K" on macOS / iOS, "Ctrl K" elsewhere. */
export function modShortcut(key: string): string {
  let platform = "";
  try {
    const nav = navigator as Navigator & { userAgentData?: { platform?: string } };
    platform = nav.userAgentData?.platform || nav.platform || nav.userAgent || "";
  } catch {
    // ignore when navigator is unavailable
  }
  return formatShortcut(key, platform);
}

export function notesLabels() {
  try {
    return getLocale().toLowerCase().startsWith("zh") ? ZH : EN;
  } catch {
    return ZH;
  }
}
