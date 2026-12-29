import { ltr } from "@/utils/i18n";
import { m } from "@/paraglide/messages.js";
import type { Glyph } from "@/components/chat/glyphs";
import type { ShellInvocation, ShellSegment } from "./shell";
import {
  baseName,
  fileGlyph,
  fileLike,
  fileTarget,
  optionValue,
  phrases,
  plain,
  plainTarget,
  RANK,
  type Step,
  type StepContext,
} from "./stepVocabulary";

function messageLine(message: string | undefined): string | null {
  const line = message?.split("\n").map((value) => value.trim()).find(Boolean);
  if (!line) return null;
  return line.length > 72 ? `${line.slice(0, 71)}…` : line;
}

function commitMessage(args: string[], segment: ShellSegment, at: number, context: StepContext): string | null {
  for (let index = 0; index < args.length; index++) {
    const arg = args[index];
    if (arg === "-m" || arg === "--message") {
      const value = args.at(index + 1);
      if (value !== undefined && !value.includes("$(")) return messageLine(value);
      return messageLine(context.segments.slice(0, at).reverse().find((previous) => previous.heredoc !== undefined)?.heredoc);
    }
    if (arg.startsWith("--message=")) return messageLine(arg.slice("--message=".length));
    if (/^-[a-zA-Z]*m$/.test(arg)) return messageLine(args[index + 1]);
    if ((arg === "-F" || arg === "--file" || arg === "--stdin") && segment.heredoc !== undefined) return messageLine(segment.heredoc);
  }
  return null;
}

export function vcsStep(invocation: ShellInvocation, segment: ShellSegment, at: number, context: StepContext): Step | null {
  const { name, args } = invocation;
  if (name !== "git" && name !== "jj") return null;
  const tool = name === "git" ? "Git" : "jj";
  let index = 0;
  while (args[index]?.startsWith("-")) {
    if (["-C", "-c", "-R", "--repository", "--git-dir", "--work-tree", "--at-op", "--config"].includes(args[index])) index++;
    index++;
  }
  const action = args[index];
  const rest = args.slice(index + 1);
  const positional = rest.filter((arg) => !arg.startsWith("-"));
  const valueOf = (...flags: string[]) => optionValue(rest, ...flags);
  const vcs = (icon: Glyph, rank: number, label: string, progress: string) => plain("command", icon, rank, label, progress);
  const status = () => vcs("git-branch", RANK.vcsRead, m.activity_checked_vcs_status({ tool }), m.activity_checking_vcs_status({ tool }));
  const diff = () => vcs("git-compare", RANK.vcsRead, m.chat_panel_reviewed_code_changes(), m.activity_reviewing_code_changes());
  const history = () => vcs("history", RANK.vcsRead, m.activity_read_vcs_history({ tool }), m.activity_reading_vcs_history({ tool }));
  const committed = (message: string | null) => message
    ? vcs("git-commit", RANK.vcsWrite, m.activity_committed({ message: ltr(message) }), m.activity_committing({ message: ltr(message) }))
    : vcs("git-commit", RANK.vcsWrite, m.activity_committed_changes(), m.activity_committing_changes());
  const pushed = (target: string | undefined) => target
    ? vcs("upload", RANK.vcsWrite, m.activity_pushed_target({ target: ltr(target) }), m.activity_pushing_target({ target: ltr(target) }))
    : vcs("upload", RANK.vcsWrite, m.activity_pushed_changes(), m.activity_pushing_changes());
  const pulled = () => vcs("download", RANK.install, m.activity_pulled_changes(), m.activity_pulling_changes());
  const switched = (target: string) => vcs("git-branch", RANK.vcsWrite, m.activity_switched_to({ target: ltr(target) }), m.activity_switching_to({ target: ltr(target) }));
  const rebased = (target: string | undefined) => target
    ? vcs("git-branch", RANK.vcsWrite, m.activity_rebased_onto({ target: ltr(target) }), m.activity_rebasing_onto({ target: ltr(target) }))
    : vcs("git-branch", RANK.vcsWrite, m.activity_rebased_changes(), m.activity_rebasing_changes());
  const restored = (paths: string[]): Step => paths.length > 0
    ? { kind: "edit", icon: "undo", rank: RANK.vcsWrite, phrase: phrases.restored, targets: paths.map((path) => fileTarget(path, at, context)) }
    : vcs("undo", RANK.vcsWrite, m.activity_restored_changes(), m.activity_restoring_changes());
  const readAt = (ref: string, path: string): Step | null => {
    const file = fileLike(path);
    if (!file) return null;
    const name = baseName(file);
    return { kind: "read", icon: fileGlyph(name), rank: RANK.read, phrase: phrases.read, targets: [{ name, file: { name, path: file, ref } }] };
  };

  if (name === "git") {
    switch (action) {
      case "status":
        return status();
      case "diff":
        return diff();
      case "log":
      case "shortlog":
      case "reflog":
      case "blame":
        return history();
      case "show": {
        const object = positional.at(0);
        const separator = object?.indexOf(":") ?? -1;
        if (object && separator > 0) return readAt(object.slice(0, separator), object.slice(separator + 1));
        const rev = plainTarget(object) ?? "HEAD";
        return vcs("git-commit", RANK.vcsRead, m.activity_read_commit({ target: ltr(rev) }), m.activity_reading_commit({ target: ltr(rev) }));
      }
      case "commit":
        return committed(commitMessage(rest, segment, at, context));
      case "add":
        return vcs("git-commit", RANK.files, m.activity_staged_changes(), m.activity_staging_changes());
      case "push":
        return pushed(positional[1]);
      case "pull":
      case "fetch":
        return pulled();
      case "checkout":
      case "switch": {
        const created = valueOf("-b", "-B", "-c", "-C", "--orphan");
        if (created) return vcs("git-branch", RANK.vcsWrite, m.activity_created_branch({ target: ltr(created) }), m.activity_creating_branch({ target: ltr(created) }));
        const separator = rest.indexOf("--");
        if (separator >= 0) return restored(rest.slice(separator + 1));
        const target = positional[0];
        return target ? switched(target) : null;
      }
      case "restore":
        return restored(positional);
      case "rebase":
        return rebased(positional[0]);
      case "merge":
        return positional[0] ? vcs("git-merge", RANK.vcsWrite, m.activity_merged_target({ target: ltr(positional[0]) }), m.activity_merging_target({ target: ltr(positional[0]) })) : null;
      case "stash":
        return vcs("git-branch", RANK.vcsWrite, m.activity_stashed_changes(), m.activity_stashing_changes());
      case "branch":
        return positional.length === 0 || rest.includes("--list")
          ? vcs("git-branch", RANK.vcsRead, m.activity_listed_branches(), m.activity_listing_branches())
          : null;
      default:
        return null;
    }
  }

  switch (action) {
    case "st":
    case "status":
      return status();
    case "diff":
    case "interdiff":
      return diff();
    case "log":
    case "obslog":
    case "evolog":
    case "op":
      return history();
    case "show": {
      const rev = plainTarget(positional[0]) ?? "@";
      return vcs("git-commit", RANK.vcsRead, m.activity_read_commit({ target: ltr(rev) }), m.activity_reading_commit({ target: ltr(rev) }));
    }
    case "file": {
      if (rest[0] !== "show") return null;
      const ref = valueOf("-r", "--revision") ?? "@";
      const path = rest.slice(1).filter((arg, at, all) => !arg.startsWith("-") && !["-r", "--revision"].includes(all[at - 1]))[0];
      return path ? readAt(ref, path) : null;
    }
    case "desc":
    case "describe": {
      const message = commitMessage(rest, segment, at, context);
      return message
        ? vcs("git-commit", RANK.vcsWrite, m.activity_described_change({ message: ltr(message) }), m.activity_describing_change({ message: ltr(message) }))
        : vcs("git-commit", RANK.vcsWrite, m.activity_described_the_change(), m.activity_describing_the_change());
    }
    case "commit":
    case "ci":
      return committed(commitMessage(rest, segment, at, context));
    case "new":
      return vcs("git-commit", RANK.vcsWrite, m.activity_started_change(), m.activity_starting_change());
    case "squash":
      return vcs("git-merge", RANK.vcsWrite, m.activity_squashed_changes(), m.activity_squashing_changes());
    case "edit":
      return positional[0] ? switched(positional[0]) : null;
    case "rebase":
      return rebased(valueOf("-d", "--destination", "-o", "--onto"));
    case "restore":
      return restored(positional);
    case "abandon":
      return vcs("trash", RANK.vcsWrite, m.activity_abandoned_change(), m.activity_abandoning_change());
    case "git":
      if (rest[0] === "push") return pushed(valueOf("-b", "--bookmark", "-c", "--change"));
      if (rest[0] === "fetch") return pulled();
      return null;
    case "bookmark":
    case "b": {
      const target = rest.slice(1).find((arg, at, all) => !arg.startsWith("-") && !["-r", "--revision", "--to"].includes(all[at - 1]));
      if (["set", "s", "create", "c", "move", "m"].includes(rest[0]) && target) {
        return vcs("bookmark", RANK.vcsWrite, m.activity_set_bookmark({ target: ltr(target) }), m.activity_setting_bookmark({ target: ltr(target) }));
      }
      if (rest[0] === "list" || rest[0] === "l") return vcs("git-branch", RANK.vcsRead, m.activity_listed_branches(), m.activity_listing_branches());
      return null;
    }
    default:
      return null;
  }
}

export function githubStep({ name, args }: ShellInvocation): Step | null {
  if (name !== "gh") return null;
  const [area, action] = args;
  const number = args.slice(2).find((arg) => /^#?\d+$/.test(arg) || /\/(?:pull|issues)\/\d+/.test(arg));
  const ref = number ? `#${number.replace(/^#/, "").replace(/^.*\/(?:pull|issues)\//, "")}` : null;
  const gh = (icon: Glyph, rank: number, label: string, progress: string) => plain("command", icon, rank, label, progress);
  if ((area === "pr" || area === "issue") && (action === "list" || action === "status")) {
    return gh("globe", RANK.github, m.activity_queried_github(), m.activity_querying_github());
  }
  if (area === "pr") {
    switch (action) {
      case "view":
      case "diff":
        return ref
          ? gh("pull-request", RANK.github, m.activity_viewed_pull_request({ target: ltr(ref) }), m.activity_viewing_pull_request({ target: ltr(ref) }))
          : gh("pull-request", RANK.github, m.activity_viewed_the_pull_request(), m.activity_viewing_the_pull_request());
      case "checks":
        return gh("ci", RANK.github, m.activity_checked_ci(), m.activity_checking_ci());
      case "create": {
        const title = messageLine(optionValue(args, "-t", "--title"));
        return title
          ? gh("pull-request", RANK.vcsWrite, m.activity_opened_pull_request({ title: ltr(title) }), m.activity_opening_pull_request({ title: ltr(title) }))
          : gh("pull-request", RANK.vcsWrite, m.activity_opened_a_pull_request(), m.activity_opening_a_pull_request());
      }
      case "merge":
        return gh("git-merge", RANK.vcsWrite, m.activity_merged_pull_request(), m.activity_merging_pull_request());
      case "comment":
      case "review":
        return gh("message", RANK.github, m.activity_commented_on_github(), m.activity_commenting_on_github());
      default:
        return null;
    }
  }
  if (area === "issue") {
    if (action === "view") {
      return ref
        ? gh("issue", RANK.github, m.activity_viewed_issue({ target: ltr(ref) }), m.activity_viewing_issue({ target: ltr(ref) }))
        : null;
    }
    if (action === "comment") return gh("message", RANK.github, m.activity_commented_on_github(), m.activity_commenting_on_github());
    return null;
  }
  if (area === "run" || area === "workflow") return gh("ci", RANK.github, m.activity_checked_ci(), m.activity_checking_ci());
  if (["api", "search", "release", "repo", "label"].includes(area)) {
    return gh("globe", RANK.github, m.activity_queried_github(), m.activity_querying_github());
  }
  return null;
}
