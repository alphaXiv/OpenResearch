---
name: orx-experiment-tree
description: "Plan the experiment tree and what to try next. Use before creating, editing or restructuring experiments, after a run finishes, and when reporting progress."
---

A project is a **tree of experiment nodes**. The root (**baseline**) holds the
starting code and a **run command**: the single shell command that trains or
evaluates the node and prints its results to the run log. Every other node is a
**child** branched off a parent, inheriting its code and its run command.

Create a node only when a planned run will establish a baseline or test a
hypothesis relevant to the project, and put a code change on it only if it
serves that. No nodes for unrelated cleanup, refactors, bug fixes or
dependency updates.

## Cardinal rules

1. **Never change a node's code once a run has answered it.** Its branch is the
   code that result came from; branch a child instead. Its description still
   takes what the run taught (references/notes.md). A run that answered nothing
   (a crash, an OOM, a missing dep) leaves the node provisional: fix it in place
   and re-run the same node.
2. **The run command and environment are a fixed contract.** Children inherit
   them; never rewrite them or give siblings different commands or env vars.
3. **Vary code, not knobs in the command.** Each idea is a change committed on
   its node's branch.
4. **Grow the tree downward.** Siblings are the co-equal options of one
   decision; the next round descends onto the previous round's winner.

## The loop

1. Read the parent's code in your worktree (`orx-git`) and its run command with
   `orx exp status <expId>`.
2. Form one round: the co-equal options of a single decision.
3. Create each option as a sibling under the baseline (first round only) or the
   previous round's winner. Short title, the setting that varies first; a
   description of two or three sentences saying why the node exists and what
   it changes (references/notes.md):
   ```sh
   orx create-experiment --parent <parentId> --title "LR 3e-5" \
     --description "Is the default LR too high? Set the LR in config.yaml to 3e-5."
   ```
4. Commit the change on the printed branch (`orx/<slug>`); leave the run command
   alone.
5. Launch with `orx exp run <childId>` (`orx-compute`), then end your turn.
   Results arrive as messages in this chat.
6. On each message, reconcile every newly terminal run in `orx runs`,
   read its result from the file `orx logs <runId>` reports (`orx-results`
   interprets it), then **repair**, **refill**, **promote** the winner, or **review** the direction.
   Once a run answers a node, add what it taught to the node's description
   (references/notes.md). Outside a swarm, weigh the playbook's swarm rule before
   forming the next round.

When the work is open-ended, run `orx research start "<goal>"` before the first
round: after each of your turns orx asks you to have a fresh reviewer check your
progress (references/review.md). When the goal is met, or after ~3 results in a
row that didn't beat the best, review the direction: refine, pivot to an adjacent
idea, raise the bar, or stop. When an idea closes or the goal is met, write up the
tree as a descriptively named project artifact (see `orx-reports` for naming and
folders).

Close any turn that ran or changed experiments with a short experiment summary:
one line per relevant node with what it tested, its status, and the headline
result. Tag each result as the playbook's Replies section says. Plain
questions and turns that launch or change no experiments need no summary.

## Read when

If a reference beside this skill can't be read, `orx skill experiment-tree/<name>`
prints it.

- references/first-launch.md — before the baseline's first run
- references/loop.md — driving a project toward a goal: each loop step in full, with examples and the four moves after a result
- references/repair.md — a run failed, or ended without answering its node
- references/review.md — orx asks you to review your progress, results stalled, or the goal is met
- references/tree-shape.md — choosing a new node's parent, or checking the tree's shape at the start of a round
- references/notes.md — reading or writing an experiment's description: why it exists, then what it taught
- references/restructure.md — before moving, archiving, unarchiving or deleting an experiment
