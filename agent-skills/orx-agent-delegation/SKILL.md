---
name: orx-agent-delegation
description: "Hand work to another model or chat, or find the chats around you, through the orx MCP tools. Use whenever work splits into independent pieces, and before delegating, opening another chat, or coordinating with other chats."
---

# Delegate to another chat

When the playbook assigns experiment execution, use `experiment-executor`
directly for that work, including run views and their verification or repair.
Skip model discovery and omit route and effort overrides. Delegate once for
the launch and its view, with the same request ID on retries. For follow-ups,
send the run ID and specific issue to the existing matching executor. If the
configured route changed, delegate a new view-only task with a new ID.

Delegation is the default way to work, not an optimization. Before a task of
more than a few steps, split it and decide what each delegate takes, then start
them. Any piece you can describe in a standalone brief is a delegate's when it
can run while you do other work, or when it is a long read whose answer you
need but whose details you don't: exploring an unfamiliar codebase, reading or
comparing logs and runs, preparing a baseline's code, a figure, a report
section, an ablation's code, or a second approach to the same problem. Start
every independent piece before you `wait` on any, then work on what remains
yours. Do work yourself only when it is a quick lookup, needs the conversation
with the user, decides what the others do, or a skill says to do it yourself,
such as literature retrieval; otherwise, when unsure, delegate. When your task
says you are a delegate, start delegates of your own only if it allows you to
and a piece is large.

A delegate's context is its own, so a long read it does costs yours only its
answer. For reading and searching, pick a small, fast model from `models` (such
as a Haiku, `-flash` or `-mini` id) or a lower `effort`; use a strong model for
design and code that must be right.

The orx MCP server's tools are the only way to start another chat. `models`
lists the versioned models you can name. `delegate` starts a chat on one and
returns at once; you are subscribed to it, so its answer, or a question it
asks, arrives here as a new message. Call `wait` only when you cannot continue
without the answer, and end your turn otherwise.

A delegate starts with nothing but its task. Write a standalone brief: the
project, experiment or commit, constraints, permitted compute, expected output,
and definition of done. Launch runs yourself unless the user authorized a
delegate to; then name the compute it may use, and otherwise forbid launches.
To pass the user's own words or a screenshot, cite the message's ref
(`msg_3fa9c1d2`) in the task instead of retyping it. When its answer feeds your
reply, ask for the paths, line ranges, run ids and numbers behind each claim,
and read those lines yourself before you cite them.

- **Worktree.** By default a delegate works in this chat's worktree, so give
  parallel delegates separate files. A shared worktree is one checkout on one
  branch, so a delegate that needs another branch, such as an ablation's or a
  second approach's experiment branch, or whose edits could overlap yours or
  another's, gets `worktree: "own"`: a fresh worktree from the project's
  baseline. It is still your delegate, so it stays out of the sidebar. Commit
  first and name the commit in the task when it should start from your work. Its changes never merge here automatically.
- **Independent chats.** `notify: false` starts a chat that is not your
  delegate: your side chat, or with `worktree: "own"` a top-level chat in the
  user's sidebar. Start a top-level chat only when the user asks for one. You
  do not hear from it unless you `subscribe`, and you cannot `cancel` it. Do not open one as a substitute for
  a follow-up message; `send` the chat you already have.
- **Nesting.** A delegate may delegate only when you allow it with
  `canDelegate` or the user's setting does. Keep nesting shallow.
- **Questions.** `answer` a delegate's question when the brief already
  decides it; otherwise ask the user. Approvals are the user's.
- **Effort.** Pass `effort` from `models` only when the task needs more or less
  reasoning than the route's default.
- **Finding chats.** `chats` lists the chats around you: `view: "inbox"` or
  `"working"` for the top of the user's sidebar, `query` to search every chat,
  Done ones included, or `relation` (`parent`, `children`, `siblings`,
  `tree`) to walk the chats that started one another; pass a listed chat as
  `of` to step through the tree. Before you edit shared files as a delegate,
  check your `siblings` for one already on them. Before you ask the user
  something your parent's brief might settle, `send` your parent.
- **Steering.** `send` joins a chat's running turn when its agent takes
  messages mid-turn and queues for its next turn otherwise; it never
  interrupts. A message that joins your running turn ends your `wait` so you
  can read it.
- **Retries.** Give `delegate` and `send` a `clientRequestId` when you may
  retry, so a retry does not start the work twice.
