---
name: orx-reports
description: "Write files meant to outlast the chat into the artifacts directory. Use before writing a report, a summary or any other artifact."
---

Write deliverables to the absolute Artifacts directory in the playbook.
It is shared by all chats in the project. The `artifacts/` prefix in a chat
link refers to that directory. A similarly named folder in the worktree
won't appear in the Artifacts panel.

Keep scratch files, checkpoints and large intermediate outputs elsewhere.
If a script writes the deliverable in the worktree, move it into the
Artifacts directory or copy it if Git tracks it. Open the final copy and
check that its links, data and images work there before sharing it.

Use a descriptive filename for each output. For example:

```text
<artifacts-dir>/
  research-summary.md
  literature-review.md
  learning-rate-study/
    learning-rate-study.md
    loss-curves.html
    final-accuracy.svg
```

Read the `orx-figures` module before writing any figure; a default
matplotlib plot does not meet the bar the reports are held to.

Check reported measurements against the files located by `orx logs <runId>`.

Use relative links within reports, for example
`![Final accuracy](final-accuracy.svg)` from `learning-rate-study.md`.
In the chat handoff, link every finished output by its full path, for example
`[final-accuracy.svg](artifacts/learning-rate-study/final-accuracy.svg)`.
