import { m } from "@/paraglide/messages.js";
import type { Glyph } from "@/components/chat/glyphs";
import type { ShellSegment } from "./shell";

export type ToolActivityKind = "skill" | "read" | "search" | "edit" | "web" | "agent" | "project" | "run" | "log" | "command";

export interface ActivityFile {
  name: string;
  path: string;
  ref?: string;
}

export interface Target {
  name: string;
  file?: ActivityFile;
}

interface Phrase {
  done: (target: string) => string;
  doing: (target: string) => string;
}

export interface Step {
  kind: ToolActivityKind;
  icon: Glyph;
  rank: number;
  phrase?: Phrase;
  targets?: Target[];
  label?: string;
  progress?: string;
  runs?: string;
  writes?: string;
}

export const RANK = {
  edit: 90,
  vcsWrite: 80,
  test: 75,
  build: 70,
  check: 65,
  format: 62,
  install: 60,
  script: 55,
  command: 50,
  remote: 50,
  web: 45,
  github: 45,
  stop: 44,
  files: 42,
  data: 38,
  read: 30,
  vcsRead: 28,
  search: 25,
  list: 20,
  wait: 15,
  info: 10,
} as const;

export const phrases = {
  read: { done: (target: string) => m.activity_read_target({ target }), doing: (target: string) => m.activity_reading_target({ target }) },
  viewed: { done: (target: string) => m.activity_viewed_target({ target }), doing: (target: string) => m.activity_viewing_target({ target }) },
  counted: { done: (target: string) => m.activity_counted_lines({ target }), doing: (target: string) => m.activity_counting_lines({ target }) },
  edited: { done: (target: string) => m.activity_edited_target({ target }), doing: (target: string) => m.activity_editing_target({ target }) },
  wrote: { done: (target: string) => m.activity_wrote_target({ target }), doing: (target: string) => m.activity_writing_target({ target }) },
  wroteAndRan: { done: (target: string) => m.activity_wrote_and_ran({ target }), doing: (target: string) => m.activity_writing_and_running({ target }) },
  deleted: { done: (target: string) => m.activity_deleted_target({ target }), doing: (target: string) => m.activity_deleting_target({ target }) },
  createdFolder: { done: (target: string) => m.activity_created_folder({ target }), doing: (target: string) => m.activity_creating_folder({ target }) },
  moved: { done: (target: string) => m.activity_moved_target({ target }), doing: (target: string) => m.activity_moving_target({ target }) },
  copied: { done: (target: string) => m.activity_copied_target({ target }), doing: (target: string) => m.activity_copying_target({ target }) },
  listed: { done: (target: string) => m.activity_listed_target({ target }), doing: (target: string) => m.activity_listing_target({ target }) },
  ran: { done: (command: string) => m.activity_ran_command({ command }), doing: (command: string) => m.activity_running_command({ command }) },
  restored: { done: (target: string) => m.activity_restored_target({ target }), doing: (target: string) => m.activity_restoring_target({ target }) },
  installed: { done: (target: string) => m.activity_installed_target({ target }), doing: (target: string) => m.activity_installing_target({ target }) },
  stopped: { done: (target: string) => m.activity_stopped_target({ target }), doing: (target: string) => m.activity_stopping_target({ target }) },
  fetched: { done: (target: string) => m.activity_fetched_target({ target }), doing: (target: string) => m.activity_fetching_target({ target }) },
  queried: { done: (target: string) => m.activity_queried_target({ target }), doing: (target: string) => m.activity_querying_target({ target }) },
  lookedUp: { done: (target: string) => m.activity_looked_up_target({ target }), doing: (target: string) => m.activity_looking_up_target({ target }) },
  help: { done: (target: string) => m.activity_read_help_for({ target }), doing: (target: string) => m.activity_reading_help_for({ target }) },
} satisfies Record<string, Phrase>;

export const plain = (kind: ToolActivityKind, icon: Glyph, rank: number, label: string, progress: string): Step =>
  ({ kind, icon, rank, label, progress });

export interface StepContext {
  segments: ShellSegment[];
  workdir: string | null;
}
