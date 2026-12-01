import assert from "node:assert/strict";
import { describe, test } from "node:test";

import type { createDialogs } from "../src/dialog.tsx";
import {
  fileMentionContext,
  insertFileMention,
  insertMentionToken,
  matchFileMentions,
  mentionCandidates,
  PAPER_LINK,
  paperToken,
  splitMentionPath,
} from "../src/fileMentions.ts";
import type { FileMentionContext } from "../src/fileMentions.ts";
import { artifactFiles, looksLikeFilePath, resolveArtifactReference, resolveFileReference } from "../src/fileReferences.ts";
import type { FileResolution } from "../src/fileReferences.ts";
import {
  conflictAfterRefresh,
  confirmFileDiscard,
  confirmingFileDiscard,
  createFileBuffer,
  fileBufferContent,
  FileBufferSession,
  updateFileDraft,
} from "../src/fileSync.ts";
import type { FileBufferState } from "../src/fileSync.ts";

describe("file mentions", () => {
  const pool = mentionCandidates(["README.md", "src/main.rs", "src/store/mod.rs", "ui/src/main.tsx"]);

  const contextAt = (text: string, cursor: number): FileMentionContext => {
    const context = fileMentionContext(text, cursor);
    assert.ok(context, `no mention at ${cursor} in ${JSON.stringify(text)}`);
    return context;
  };

  test("a mention opens only where @ starts the token", () => {
    assert.deepEqual(fileMentionContext("see @src/ma", 11), { query: "src/ma", start: 4, end: 11 });
    assert.equal(fileMentionContext("mail me@example.com", 19), null);
    assert.equal(fileMentionContext("no mention", 10), null);
  });

  test("an empty or directory query lists one level, directories first", () => {
    assert.deepEqual(matchFileMentions(pool, "").map((m) => m.path), ["src/", "ui/", "README.md"]);
    assert.deepEqual(matchFileMentions(pool, "src/").map((m) => m.path), ["src/store/", "src/main.rs"]);
  });

  test("name-prefix matches rank ahead of path matches", () => {
    assert.deepEqual(matchFileMentions(pool, "main").map((m) => m.path), ["src/main.rs", "ui/src/main.tsx"]);
    assert.deepEqual(matchFileMentions(pool, "store").map((m) => m.path), ["src/store/", "src/store/mod.rs"]);
  });

  test("picking a file ends the token; picking a directory keeps it open", () => {
    assert.deepEqual(insertFileMention("read @ma please", contextAt("read @ma please", 8), { path: "src/main.rs", directory: false }), {
      text: "read @src/main.rs please",
      cursor: 18,
    });
    assert.deepEqual(insertFileMention("read @sr", contextAt("read @sr", 8), { path: "src/", directory: true }), {
      text: "read @src/",
      cursor: 10,
    });
    assert.deepEqual(insertFileMention("@ma", contextAt("@ma", 3), { path: "a.md", directory: false }), {
      text: "@a.md ",
      cursor: 6,
    });
  });

  test("matching ignores case but inserts the path as listed", () => {
    assert.deepEqual(matchFileMentions(pool, "readme").map((m) => m.path), ["README.md"]);
  });

  test("a path with whitespace is quoted, and an existing space is reused", () => {
    assert.deepEqual(insertFileMention("see @my", contextAt("see @my", 7), { path: "docs/my notes.md", directory: false }), {
      text: 'see @"docs/my notes.md" ',
      cursor: 24,
    });
    assert.deepEqual(insertFileMention("@ma\nnext", contextAt("@ma\nnext", 3), { path: "a.md", directory: false }), {
      text: "@a.md\nnext",
      cursor: 5,
    });
  });

  test("a quoted directory ends the mention like a file", () => {
    assert.deepEqual(insertFileMention("@my", contextAt("@my", 3), { path: "my dir/", directory: true }), {
      text: '@"my dir/" ',
      cursor: 11,
    });
  });

  test("menu rows split a path into name and parent, keeping a directory's slash", () => {
    assert.deepEqual(splitMentionPath("README.md"), { name: "README.md", parent: "" });
    assert.deepEqual(splitMentionPath("src/store/"), { name: "store/", parent: "src" });
    assert.deepEqual(splitMentionPath("a/b/c.rs"), { name: "c.rs", parent: "a/b" });
  });

  test("a paper token reads back as the paper it cites", () => {
    const token = paperToken({ title: "Attention [Is] All\nYou Need", url: "https://www.alphaxiv.org/abs/1706.03762" });
    assert.equal(token, "[Attention Is All You Need](https://www.alphaxiv.org/abs/1706.03762)");
    const [match] = `see ${token} please`.matchAll(PAPER_LINK);
    assert.ok(match);
    assert.deepEqual({ ...match.groups }, { paperTitle: "Attention Is All You Need", paperUrl: "https://www.alphaxiv.org/abs/1706.03762" });
  });

  test("a picked token replaces the @query and leaves the caret after its space", () => {
    const text = "compare @atten with this";
    assert.deepEqual(insertMentionToken(text, contextAt(text, 14), "chat_x"), { text: "compare chat_x with this", cursor: 15 });
  });
});

describe("file references", () => {
  const entries = ["README.md", "src/train.py", "src/data/loader.py", "scripts/train.py", "ui/src/[id].tsx", "configs/base.yaml"];

  const choices = (resolution: FileResolution): { paths: string[]; total: number } => {
    assert.equal(resolution.kind, "choices");
    return resolution;
  };

  test("only path-shaped code reads as a file reference", () => {
    for (const text of ["src/train.py", "train.py:42", "src/**/*.py", "scripts/train.py#L3-L9"]) {
      assert.equal(looksLikeFilePath(text), true, text);
    }
    for (const text of ["configs/", "/etc/hosts", "../x.py", "v1", "e.g.", "two words.py", "https://a.b/c.py", "torch"]) {
      assert.equal(looksLikeFilePath(text), false, text);
    }
  });

  test("an exact repo path is certain and keeps its line", () => {
    assert.deepEqual(resolveFileReference(entries, "src/train.py:42"), { kind: "exact", path: "src/train.py", line: 42 });
    assert.deepEqual(resolveFileReference(entries, "./README.md"), { kind: "exact", path: "README.md", line: undefined });
  });

  test("a bare name or trailing directories is a choice, never a guess", () => {
    assert.deepEqual(choices(resolveFileReference(entries, "train.py")).paths, ["scripts/train.py", "src/train.py"]);
    assert.deepEqual(choices(resolveFileReference(entries, "data/loader.py")).paths, ["src/data/loader.py"]);
    assert.equal(resolveFileReference(entries, "SRC/Train.py").kind, "choices");
  });

  test("globs list every match, anchored by their directory", () => {
    assert.deepEqual(choices(resolveFileReference(entries, "src/**/*.py")).paths, ["src/train.py", "src/data/loader.py"]);
    assert.deepEqual(choices(resolveFileReference(entries, "*.yaml")).paths, ["configs/base.yaml"]);
    assert.deepEqual(choices(resolveFileReference(entries, "src/*.{py,md}")).paths, ["src/train.py"]);
    assert.equal(resolveFileReference(entries, "src/*.rs").kind, "none");
  });

  test("a long match list is capped but reports its full size", () => {
    const many = Array.from({ length: 450 }, (_, i) => `gen/part${i}.py`);
    const resolved = choices(resolveFileReference(many, "gen/*.py"));
    assert.equal(resolved.paths.length, 200);
    assert.equal(resolved.total, 450);
  });

  test("text that names no file resolves to nothing", () => {
    assert.equal(resolveFileReference(entries, "torch.nn").kind, "none");
    assert.equal(resolveFileReference(entries, "missing/file.py").kind, "none");
  });

  test("bracketed names match literally", () => {
    assert.equal(resolveFileReference(entries, "ui/src/[id].tsx").kind, "exact");
  });

  test("an artifact cited with or without its prefix resolves in the artifacts directory", () => {
    const files = artifactFiles([
      { name: "report.md", path: "report.md", isDir: false, size: 1, modifiedAt: 0 },
      { name: "exp1", path: "exp1", isDir: true, size: 0, modifiedAt: 0, children: [
        { name: "results_table.md", path: "exp1/results_table.md", isDir: false, size: 1, modifiedAt: 0 },
      ] },
    ]);
    assert.deepEqual(files, ["report.md", "exp1/results_table.md"]);
    assert.deepEqual(resolveArtifactReference(files, "report.md"), { kind: "exact", path: "artifacts/report.md", line: undefined });
    assert.deepEqual(resolveArtifactReference(files, "artifacts/report.md:4"), { kind: "exact", path: "artifacts/report.md", line: 4 });
    assert.deepEqual(choices(resolveArtifactReference(files, "results_table.md")).paths, ["artifacts/exp1/results_table.md"]);
    assert.deepEqual(choices(resolveArtifactReference(files, "artifacts/results_table.md")).paths, ["artifacts/exp1/results_table.md"]);
    assert.equal(resolveArtifactReference(files, "artifacts/missing.md").kind, "none");
    assert.deepEqual(resolveArtifactReference(files, "./Artifacts/report.md"), { kind: "exact", path: "artifacts/report.md", line: undefined });
  });
});

describe("file sync", () => {
  type ConfirmOptions = Parameters<ReturnType<typeof createDialogs>["showConfirmDialog"]>[0];

  let dialogOptions: ConfirmOptions | undefined;
  let dialogError: Error | null = null;
  const showConfirmDialog = (options: ConfirmOptions) => {
    if (dialogError) throw dialogError;
    dialogOptions = options;
  };

  const snapshot = (session: FileBufferSession): FileBufferState => {
    const buffer = session.getSnapshot();
    assert.ok(buffer);
    return buffer;
  };

  test("file buffers preserve line endings and only conflict after a dirty disk change", () => {
    const clean = createFileBuffer("notes.txt", "one\r\ntwo\r\n", "v1");
    assert.equal(fileBufferContent(clean), "one\r\ntwo\r\n");
    assert.equal(conflictAfterRefresh(clean, "v2", true), null);

    const dirty = { ...clean, draft: "one\nchanged\n" };
    assert.equal(conflictAfterRefresh(dirty, "v1", true), null);
    assert.deepEqual(conflictAfterRefresh(dirty, "v2", true), {
      currentVersion: "v2",
      exists: true,
    });
    assert.deepEqual(conflictAfterRefresh(dirty, null, false), {
      currentVersion: null,
      exists: false,
    });
  });

  test("discard confirmation protects blur-save until confirmed or canceled", async () => {
    for (const answer of [false, true]) {
      const pending = confirmFileDiscard("Discard?", showConfirmDialog);
      assert.equal(confirmingFileDiscard, true);
      const options = dialogOptions;
      assert.ok(options);
      assert.equal(options.description, "Discard?");
      assert.equal(options.destructive, true);
      if (answer) await options.onConfirm();
      else if (typeof options.onCancel === "function") await options.onCancel();
      else assert.fail(`onCancel is ${options.onCancel}`);
      assert.equal(await pending, answer);
      assert.equal(confirmingFileDiscard, false);
    }

    dialogError = new Error("dialog unavailable");
    await assert.rejects(confirmFileDiscard("Discard?", showConfirmDialog), dialogError);
    assert.equal(confirmingFileDiscard, false);
    dialogError = null;
  });

  test("undoing to the baseline clears the conflict without changing the saved version", () => {
    const clean = createFileBuffer("notes.txt", "baseline", "v1");
    const dirty: FileBufferState = { ...clean, draft: "draft", conflict: { currentVersion: "v2", exists: true } };
    assert.deepEqual(updateFileDraft(dirty, "baseline"), clean);
    assert.deepEqual(updateFileDraft(dirty, "new draft").conflict, dirty.conflict);
  });

  test("a pending save survives viewer unmount and updates the remounted buffer", () => {
    const session = new FileBufferSession();
    session.set(updateFileDraft(createFileBuffer("paper.tex", "original", "v1"), "saved edit"));
    let firstNotifications = 0;
    const unmount = session.subscribe(() => firstNotifications++);
    session.setSaving(true);
    const revisionDuringSave = session.saveRevision;
    unmount();
    const displayed: (FileBufferState | null)[] = [];
    const remount = session.subscribe(() => { displayed.push(session.getSnapshot()); });
    session.saved("saved edit", "v2");
    session.setSaving(false);
    const remounted = displayed.at(-1);
    assert.ok(remounted);
    assert.equal(firstNotifications, 1);
    assert.equal(remounted.draft, "saved edit");
    assert.equal(remounted.version, "v2");
    assert.equal(session.needsProtection, false);
    assert.equal(session.saving, false);
    assert.equal(revisionDuringSave, 1);
    remount();
  });

  test("save completion preserves edits made after returning to the tab", () => {
    const session = new FileBufferSession();
    session.set(updateFileDraft(createFileBuffer("paper.tex", "original", "v1"), "first edit"));
    session.setSaving(true);
    session.set(updateFileDraft(snapshot(session), "second edit"));
    session.saved("first edit", "v2");
    session.setSaving(false);
    assert.equal(snapshot(session).draft, "second edit");
    assert.equal(snapshot(session).baseline, "first edit");
    assert.equal(snapshot(session).version, "v2");
    assert.equal(session.needsProtection, true);
    session.set(null);
    session.saved("second edit", "v3");
    assert.equal(session.getSnapshot(), null);
    assert.equal(session.needsProtection, false);
  });

  test("undo during a pending save remains protected until the saved baseline is known", () => {
    const session = new FileBufferSession();
    session.set(updateFileDraft(createFileBuffer("paper.tex", "original", "v1"), "pending"));
    session.setSaving(true);
    session.set(updateFileDraft(snapshot(session), "original"));
    assert.equal(session.needsProtection, true);
    session.saved("pending", "v2");
    session.setSaving(false);
    assert.equal(session.needsProtection, true);
    assert.equal(snapshot(session).draft, "original");
    assert.equal(snapshot(session).baseline, "pending");
  });
});
