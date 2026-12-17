---
name: orx-agent-delegation
description: "Hand work to another model or chat, or find the chats around you, through the orx MCP tools. Use before delegating, opening another chat, or coordinating with other chats."
---

# Delegate to another chat

Delegate when a second opinion, a long read or work you can do in parallel
is worth the handoff. Keep decisions that depend on the conversation with
the researcher. Check what other chats are already doing before splitting
the work. Follow any limits in the relevant skill, including doing literature
retrieval yourself.

A delegate's context is its own, so a long read it does costs yours only its
answer. For reading and searching, pick a small, fast model from `models` (such
as a Haiku, `-flash` or `-mini` id) or a lower `effort`; use a strong model for
design and code that must be right.

The orx MCP server's tools are the only way to start another chat. `models`
lists the versioned models you can name. `delegate` starts a chat on one and
returns at once; you are subscribed to it, so its answer, or a question it
asks, arrives here as a new message. Call `wait` only when you cannot continue
without the answer. Continue useful work in the meantime.

A delegate starts with only its task. Explain why the question matters,
which decision the answer will inform, the relevant experiment or commit,
constraints and what to return. Launch runs yourself unless the user has
authorized a delegate to do so. State the allowed compute or rule out launches.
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
